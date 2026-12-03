---
file_id: wp-0364-sourcebook-restore-rebuild-facial-refinement
file_kind: refinement
updated_at: 2026-12-03
---

<topic id="scope" wp="WP-0364">

# Scope

Packet 8 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery table row 8: "Fresh-profile drill; every name a scrape id; the Facial folder holds exactly the chosen pictures"; needs packet 3). Thin order 0, 1, 2, 3, 8, 4, 5, 9: this packet follows WP-0359 and comes before WP-0360. It passes gate G3 ("the restore drill passes for every journaled kind before any hash-named file") for the kinds that exist now; packets 4, 5, 6, 9, 12 and 15 extend the restore and rerun the drill.

The operator approved the plan with all defaults (O1) and ruled: every file and folder VoxVulgi names is only a scrape id, there is no "readable copy" (O3); the Facial folder is a junk pre-filter after which the operator picks by hand, VoxVulgi builds no training sets (O4); no age filter anywhere, everything from pre-debut to now (O2).

What the packet does (contract `WP-0364_SOURCEBOOK_RESTORE_REBUILD_FACIAL_v1.json`):

- Restore of a safety copy into this profile: preview first, operator-started, repeatable; maps old item ids to this library by item id, content hash, service and media id, then normalised path; writes only fields this profile lacks; stops at the first damaged line (A05 to A16, A27 to A30).
- Store binding: the journal's checkpoints name the store they belong to, so a new store never repairs or extends an old safety copy; "Start new safety copy…" for that case (A07, A08).
- The removal check deferred by WP-0359: removed items are journaled, so a restore does not bring them back (A17).
- Picture hashing: pictures get their scrape id (A18, A19).
- Crate `vv`: standalone verify, rebuild into a neutral facts file, show one item; no engine, store or network (A20).
- The Facial folder from the gallery's current view, named by a scrape id, files by scrape id, hard link or copy, never overwriting (A21 to A26).
- Options "Sourcebook safety copy" panel, gallery "Send to Facial…", manual topic 7 (A31 to A33).

Non-goals: a readable copy or any name carrying a person, event, date, place, source or job; training sets; any Facial change or reading Facial decisions back (Milestone 3 C); the hash-named picture store, capture and adoption of job 0007 (packets 9 and 11); tags, subjects, events (their packets); the Media Library page; any engine file; a live-store copy.

Invariants: engine rows never change for Sourcebook except the rows the engine's own import writes for a registered picture; subscription rows are read-only to Sourcebook (restore never creates, changes or deletes them); database-first startup and shutdown order (VV-STARTUP-001 to 004, VV-DBRUNTIME-005); version 0.2.1 and `BUILD_CHANGELOG.md` unchanged; no drive letter in product code; nothing committed until the operator asks; the operator's standing rule binds every microtask.

How it relates to the project: `voxvulgi_restore` is where later packets add their kinds (tags, subjects, events, captures); `vv` is where the read client (packet 10) and agent client (packet 15) land; the Facial folder's placement list is what Milestone 3 C reads back by fingerprint; scrape ids are the names packet 9 uses for job 0007's pictures.

</topic>

<topic id="current-state" wp="WP-0364">

# Current state (read 2026-12-03, `main` at cbcfbb1 plus the uncommitted WP-0357 to WP-0359 changes)

## Crates (product/crates, source lines)

- `voxvulgi_kernel` (~1,100 incl. tests): `EntryKind` has note.text, item.hidden_everywhere, item.hash, void, repair, checkpoint (`src/journal_entry.rs`); `value_kind_for_field`; `OperationId` accepts any UUID shape (`src/ids.rs:79-91`).
- `voxvulgi_annotations` (~740): `plan_note_set`, `plan_hidden_set`, `plan_hash_set` (single item), `identity_key` puts item_id, media_path, service, media_id and hash in every item key (`src/plan.rs:101-109`); `new_row_fields` sets `removed: false` (`src/items.rs:27-31`); `ItemRow` has no `removed` or `field_save`.
- `voxvulgi_journal` (~1,530): `Journal::open` creates the primary folder and opens it for writing (`src/file.rs:241-336`), so it cannot serve as a read-only reader; torn tails are handled; the last checkpoint is found by scanning back over segments; `mirror_catch_up` refuses a mirror that differs from the primary and never overwrites it (`src/mirror.rs:36-49`); `fold` keys by (kind, item_id, field) (`src/fold.rs`).
- `voxvulgi_sourcebook_host` (~3,100 in src): `items.rs:21-24` reads identity from `library_item`, `library_download_lineage` and `media_source_identity` (so archiver items get service and media id when the engine has a `media_source_identity` row); `register.rs` (register-by-hash with path candidates in verbatim and ordinary form); `schema.rs:191-242` `plan_repair`: a (kind, item, field) whose row does not exist gets all its live tail lines voided; `registry.rs` pins the descriptor list in a test; `journal_service.rs` mirror at `<app data>/sourcebook/safety_copy_mirror/`, data root `<config>/sourcebook_data_dir.txt` or `<app data>/sourcebook_data`.

## Engine facts used (read-only)

- `media_source_identity` record key `<service>__<media_id>` with `library_item_id` (`surreal_desktop_downloads.rs:21`, index `idx_vv_source_identity_library_item`, `surreal_desktop_bootstrap.rs:93`).
- `file_status` values: `available`, `delete_pending`, `operator_deleted` (`surreal_desktop_library/files.rs:64, 149, 167`); back to `available` on undo and re-download (`:91`, `:188`); `missing` appears in migrated data. The archive admin deletes `library_item` rows (`surreal_parity_archive_admin.rs:103`).
- Local import stores `canonicalize()` paths, which on Windows are verbatim `\\?\D:\...` (`surreal_desktop_localization.rs:390-408`); the import path index is `media_path.?.lowercase()` (`surreal_desktop_bootstrap.rs:102`).
- SHA-256 via sha2 0.10.9 in `image_batch.rs` (`:5`, `:1731`, `:1795`); no BLAKE3 in any lock.
- No bridge command deletes a library item (BRIDGE lists, `surreal_desktop_bridge.rs:14-54`).

## Evidence journal

`wp_runs/WP-0359/d1d2_rerun/p08_replay/journal_primary/sbj_00000001.jsonl`: 156 lines (3 checkpoint, 54 item.hidden_everywhere, 99 note.text); every key has hash null, service null, media_id null, the profile's item_id and a `\\?\D:\...` media_path; the checkpoint `after` is `{"last_seq","rows"}`; `sbj_status.json` in the primary records last_checkpoint_seq 156, the mirror's records 0 (WP-0359 remaining_scope).

## Frontend

- `features/sourcebook/galleryModel.ts:9` `GalleryItem` already has `scrape_id`; `:153-154` the viewer shows "Scrape id" when present; no gallery row sets it today.
- `pages/OptionsPage.tsx` (5,229 lines) holds the "Sourcebook safety copy" section (`:5191`) with the WP-0359 folder buttons (`:1710-1728`).
- `Gallery.tsx` toolbar: kind buttons, Find, count, size, captions, Slideshow (`:260-305`).

## Live library

163,108 items: 1 picture, 162,896 videos (WP-0356 spike 1). Hashing all videos is not feasible; the Facial folder concerns pictures.

## Asset repository (read-only)

`D:/Projects/LLM projects/.assets/assets` at 388f29fb; `git fetch origin` on 2026-12-03 exit 0, `origin/codex/handpick` = 388f29fb (no newer content). The create-assets bootstrap was not run by the contract author; MT-01 does not need it because this packet adopts no new asset (research topic, reuse).

</topic>

<topic id="research" wp="WP-0364">

# Research basis

## Sources checked

| Area | Source | What it says, as used here |
|---|---|---|
| Hard links | [CreateHardLinkW (Microsoft)](https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-createhardlinkw) | At most 1023 links per file; all links on one volume; documented as NTFS only. |
| Hard links | [MS-FSA Appendix A](https://learn.microsoft.com/en-us/openspecs/windows_protocols/MS-FSA/4e3695bd-7574-4f24-a223-b4679c065b63), [MS-FSA FileLinkInformation](https://learn.microsoft.com/en-us/openspecs/windows_protocols/MS-FSA/891bb8eb-89f8-46ca-80b7-9f5d4e8b5583) | Hard links on NTFS, UDFS and ReFS 3.5+; unsupported volumes fail with STATUS_NOT_SUPPORTED. |
| Hard links | [PostgreSQL thread on exFAT](https://www.postgresql.org/message-id/1761834.1785506934%40sss.pgh.pa.us), [FileBot forum](https://www.filebot.net/forums/viewtopic.php?p=63498) | CreateHardLink on exFAT returns ERROR_INVALID_FUNCTION (1). |
| Hard links | [Hard links and junctions (Microsoft)](https://learn.microsoft.com/windows/win32/fileio/hard-links-and-junctions) | Links cannot reference files on other volumes. SMB behaviour beyond "no hard links on continuous-availability shares" not confirmed: handled by the copy fallback. |
| Rust std | [std::fs::hard_link](https://doc.rust-lang.org/std/fs/fn.hard_link.html), [std::fs::rename](https://doc.rust-lang.org/std/fs/fn.rename.html) | hard_link errors when the link path exists; rename replaces an existing destination on Windows. So final names are placed only by hard_link. |
| Paths | [Path Normalization (Jeremy Kuhne, Microsoft)](https://learn.microsoft.com/archive/blogs/jeremykuhne/path-normalization) | `\\?\` skips normalization; device paths otherwise identical. |
| Paths | [GetFinalPathNameByHandleW](https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-getfinalpathnamebyhandlew), [GetLongPathNameW](https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-getlongpathnamew) | Final paths come back in `\\?\` form; 8.3 names cannot be detected by a tilde, expansion needs a file system call. |
| Content addressing | [gitformat-loose(5)](https://www.man7.org/linux/man-pages/man5/gitformat-loose.5.html) | Object id = hash of content; first hex characters as a fan-out folder to keep folders small. Taken for `<3 hex>/<scrape id>`. |
| Hash choice | [arXiv 2407.08284](https://arxiv.org/abs/2407.08284), [sha2 0.11 docs](https://docs.rs/crate/sha2/0.11.1), [cpufeatures](https://docs.rs/cpufeatures) | BLAKE3 faster in software on large inputs; sha2 uses SHA-NI at runtime when present (0.11 documented; 0.10.9 UNVERIFIED). No source measured SHA-NI SHA-256 vs BLAKE3 on multi-MB files: MT-02 records MB/s. |
| Photo managers | [digiKam Scan for New Items](https://docs.digikam.org/en/maintenance_tools/maintenance_newitems.html), [KDE bug 117561](https://bugs.kde.org/show_bug.cgi?id=117561), [KDE bug 479181](https://bugs.kde.org/show_bug.cgi?id=479181) | Moved files are found by a partial hash plus size; full-file hashes are slow; metadata edits change file hashes. |
| Photo managers | [Immich libraries](https://docs.immich.app/features/libraries/), [Immich system integrity](https://docs.immich.app/administration/system-integrity) | A file moved inside an external library loses its metadata (treated as new); checksums used for integrity only. The failure this packet's ladder avoids. |
| Photo managers | [PhotoPrism duplicates](https://docs.photoprism.app/user-guide/library/duplicates) | Duplicates found by SHA1 and size. |
| Photo managers | [Lightroom Classic: locate missing photos](https://helpx.adobe.com/lightroom-classic/desktop/manage-catalogs-and-files/locate-missing-photos.html) | Relink by folder; drive-letter changes break links. Taken as the path prefix change input. |
| Restore drills | [Litestream restore](https://litestream.io/reference/restore/), [Litestream tips](https://litestream.io/tips/) | Integrity check on restore; compare rows after, a check alone can miss a gap. |
| Restore drills | [restic check](https://manpages.ubuntu.com/manpages/noble/man1/restic-check.1.html), [Kopia snapshot verify](https://kopia.io/docs/reference/command-line/common/snapshot-verify) | Structure checks differ from reading data; a real test restores into a scratch target. Taken as fresh-profile drill plus independent checks. |
| Recovery | [SQLite recovery](https://sqlite.org/recovery.html) | `.recover` salvages intact parts and parks orphans in lost_and_found; a perfect restore is the exception. Taken: stop at damage, restore the intact prefix only on request, list unmatched items. |
| Event replay | [Orisun projection rebuild](https://oexza.github.io/Orisun/docs/patterns/projection-rebuild), [Protean projection rebuilds](https://docs.proteanhq.com/patterns/projection-rebuilds-as-deployment/), [replay-safe vs replay-toxic events](https://dev.to/gabrielanhaia/event-replay-will-take-down-production-heres-how-to-tag-replay-safe-vs-replay-toxic-events-at-the-1pl0), [idempotency in CQRS](https://dev.to/ohugonnot/idempotency-in-cqrs-and-event-sourcing-part-2-commands-projections-and-outbox-4ei) | Rebuild into a fresh target; rerun must give the same result; replays must not repeat external effects. Taken: fill-only writes, rerun adds 0, registration is the only external effect and is idempotent by hash. |
| Facial | `context/06_facial_digest.md` (local, read-only digest) | Facial reads one folder; sha256 is the cross-app join key; identity_dedup caps at 20,000; runs are copy-only; no provenance-manifest import. |
| Assets | `.assets/assets` hsscrap `crates/hsscrap/src/transfer/import.rs`; Ferric `fforager-storage/src/fetch.rs`; Kumihimo `kumihimo-core/src/restore.rs` | hsscrap's import plan (Preserve, Resolve fenced by revision, Quarantined for missing references) matches the fill rule and unmatched list but uses its own transfer-record model and pulls chrono, url and pinned tempfile; Ferric uses hard_link only in a test; Kumihimo's restore is window layout. No asset owns a hard-link folder builder or a journal restore. |

Read depth (2026-12-03): the Rust std pages were fetched in full; the asset sources, the Facial digest and the repo code were read directly; the other web rows rest on search-result extracts of those pages, not full reads.

Blocked or thin: nothing blocked. Not confirmed by any source: hard links on SMB shares in general (handled by the copy fallback), sha2 0.10.9 SHA-NI use (measured in the proof), whether every archiver library item has a `media_source_identity` row (the restore report counts items per rung).

## Patterns taken

- Content id = SHA-256 of the bytes, fan-out folder by the first hex characters (Git; plan VV-0356-TD-013).
- Restore into a fresh target, verify independently, rerun gives nothing new (Litestream, restic, Kopia, projection rebuilds).
- Identity by content first, then a canonical source id, then path with a drive-change map (digiKam, Lightroom; Immich's failure mode avoided).
- Stop at the first damage; optional intact-prefix restore; list what could not be matched (SQLite recovery).
- Conflict-safe import: never overwrite local state; count what was kept (hsscrap Preserve).

## Rejected options

- BLAKE3: new packages in both locks, no cross-app use; disk reads dominate.
- A truncated or base32 scrape id: collisions possible or a second encoding next to Facial's sha256 hex.
- File type from the extension: one picture could get two names.
- Path-first identity: breaks on drive moves and re-downloads.
- Restoring without journaling: the new profile's safety copy could not restore itself.
- Overwriting on restore: loses what the operator typed in the new profile.
- Skipping damaged lines: later lines can depend on voids inside the damage.
- No store binding: the first start of a new store voids the old safety copy's tail.
- `std::fs::rename` for placement: overwrites on Windows.
- A list file inside the Facial folder: Facial would see a non-picture file; it sits next to the folder.
- Favourites or a visible selection as Facial input: hand-picking comes after Facial (O4); the selection would be a rendered subset.
- Shipping vv in the installer now: an installer change; operator question 1.
- Adopting hsscrap's import model: a different record model (plan E21 already rejected adopting its owner model).

## Selected approach

The contract's decisions `hash`, `scrape-id`, `identity-ladder`, `path-normalisation`, `store-binding`, `start-new`, `restore-journaling`, `restore-fill`, `restore-damage`, `restore-source`, `restore-run`, `registration`, `removal-check`, `picture-hashing`, `vv`, `facial-input`, `facial-folder-id`, `facial-placement` and `ui`.

## Validation plan

Pure unit tests per crate (MT-01: kernel, annotations, journal, handoff, vv); restore unit tests with fakes and host store tests on a pinned `surreal.exe` the test starts in memory (MT-02), including a 10,000-item scale test; jsdom render tests (MT-03); then the governed core build and the hidden-app proofs P01 to P12 on isolated profiles A, B, C, D and a foreign-journal profile, with an independent set check of the Facial folder and a name scan (MT-04).

</topic>

<topic id="red-team" wp="WP-0364">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| A new store damages the old safety copy | The database is lost but the data-root override survives; the first start's repair voids every live tail line of the old copy | Store binding: foreign journals get no repair, void, append or checkpoint; saves off with a sentence (A07, P02) |
| Two chains in one mirror | After "Start new safety copy" the old mirror holds another chain and catch-up fails or overwrites | Mirror moves to the first free `safety_copy_mirror_<n>`; old mirror byte-identical (A08) |
| Restore overwrites new work | The operator typed notes in the new profile before restoring | Fill only absent fields; kept counted; row bytes compared (A11, A28) |
| Restore applies damaged history | A flipped byte or missing segment in the source | Two-pass read, stop at first damage, partial only on request, never skip (A05, A14, P07) |
| Lagging status file misleads | The mirror's sbj_status.json says last checkpoint 0 | Status files never read; checkpoints from segments (A05) |
| Lines written with hash null never map by hash | WP-0359 lines carry no hash | Identity folded across an item's lines; later item.hash lines fill it (A06) |
| Drive or share moved | Paths in the journal point to D:, the library now on E: or a UNC share | Path prefix changes (up to 8), verbatim and ordinary forms, case fold (A09) |
| Wrong item matched | Two library items share a path or hash; rungs disagree | Ordered tie-break, ambiguous, disagreement and collided counts, sample list (A10) |
| Removed picture comes back | A deleted picture's file is in the pictures folder | Folded removed never registered; drill checks 0 returned (A15, A27) |
| Removal mistaken | A NAS offline makes files look missing | Only operator_deleted or a gone row counts; no file system check; back to present on re-download (A17) |
| Restore doubles history | Every restore appends the whole old journal again | Only folded values written; rerun writes 0 lines (A27) |
| Restore touches engine rows | Registration or mapping changes subscriptions or jobs | Only sb_ rows plus the import's own rows for registered pictures; subscription lists compared (A16) |
| Restore freezes the window | Long run on a slow disk | Background run, chunks under 250 ms gate hold, 50 ms pause, health and save checks during a run (A12, A37) |
| Restore runs twice at once | Operator presses Restore while an agent starts one | One run at a time, BUSY with the run id; operation id = run id (A12) |
| Hashing reads under a lock | A NAS stall holds the save gate | No lock while reading; lock-order counter; test shows the gate free (A18) |
| Hashing slows the machine | Thousands of pictures read at start | First run 10 minutes after start, per-run limits, not in Safe Mode (A17, A18) |
| Facial folder overwrites a file | A file with the same name already exists | Placement only by hard_link which fails on an existing name; conflicts reported and left (A23) |
| Facial folder name lies | The library file changes between hashing and linking | Name taken from the placed `.part` bytes (A23, A25) |
| Facial junk comes back | Facial or the operator removed junk; the view is sent again | Placement list written once; files it names that are gone are not put back (A24) |
| Facial edits the library | A tool edits a hard-linked picture in place | Manual sentence; operator question 2; Facial runs are copy-only (digest) |
| Facial gets the wrong set | Only the loaded rows are sent | Server-side walk of the canonical view to its end; independent set check (A21, A25) |
| Facial over its cap | 100,000 pictures sent; Facial dedupe caps at 20,000 | Refused above 20,000 with a sentence (A21) |
| Hard link impossible | Different volume, exFAT, SMB share, 1023 links | Copy fallback on the four error codes; injected tests (A23) |
| Names leak identity | A folder or export carries a name or date | Scrape ids only; fixed roots listed; name scan of every output (A26) |
| vv writes into the copy | Operator points `--out` into the safety-copy folder | Refused; create_new only; never over a different file (A20) |
| vv reaches the network or store | A later change adds a client | Manifest and source tests: no std::net, no process, no store (A02, A20) |
| Host crate too large | Host passes 5,000 lines | New crates take restore, handoff and vv; size reported (A01) |
| Lock drift | New crates pull new versions | Local packages only; lock diffs; no cargo update (A03) |
| Startup slower | Binding read and adoption at start | Inside the 2 s repair budget; 5+5 start comparison (A35) |
| Shutdown slower | Removal window plus restore cancel at close | 500 ms window, skipped when busy; runs stop at a boundary; source-order test (A36) |
| Proof deletes something | The removed-row case needs a delete | Row-gone case proven only on an in-memory test server; proof uses UPDATE on its own isolated store (open decision 6) |
| Live profile touched | A proof opens the operator's store | Isolated profiles only; app-data listing identical (A40) |
| Another agent's edits | Other packets edit the same files | Precondition git status; stop and report (MT-01, MT-02) |
| Compile collisions | Two agents run cargo together | Foreign compiler check and wait; -j 4; warm cache |
| Version drift | A build bumps the version | `-ExpectedVersion 0.2.1`, hashes before and after (A39) |

</topic>

<topic id="open-decisions" wp="WP-0364">

# Open decisions (defaults used by the contract until the lead or operator says otherwise)

1. **Operator question 1: ship `vv.exe` in the installed app?** Default: no in this packet; it runs from the repo build (`cargo run --offline -p vv -- verify <folder>` in `product/`, or `product/desktop/build_target/cargo_cache/release/vv.exe`). Shipping it changes the installer; the read client of packet 10 is the natural point.
2. **Operator question 2: hard links in the Facial folder.** A hard-linked file is the library picture itself: deleting it in the folder is safe, editing it in place edits the library picture. Default: hard link on the same disk, copy otherwise (plan wording). Alternative: always copy.
3. **Repo authority text.** Default: none; the manual topic and `/agent/capabilities` describe restore, the Facial folder and vv. Alternative: a short note in `CLAUDE.md` and `AGENTS.md`.
4. **Upkeep start values.** Daily removal check 20,000 ids or 5 s; hashing 2,000 files, 2 GiB or 10 minutes per run; shutdown window 500 ms. Default: keep until a live measurement; the proof records the hashing rate.
5. **A "Removed" view.** Removed items already leave the gallery (file not available). Default: no view in this packet.
6. **Row-gone removal on a proof profile.** The standing rule forbids deleting a row on a proof profile's store. Default: the case is proven by a host store test on an in-memory test server; the hidden drill covers `operator_deleted`.
7. **Host size.** The host grows from about 3,100 to about 4,200 source lines. Default: accept; packet 5 starts `voxvulgi_sourcebook` for every other record.
8. **Facial root.** Default: `<sourcebook data root>/handoff/`, no separate setting (the data root is already a setting and goes to the data disk with "Move folder…"; existing handoff folders stay where they were made). Alternative: its own Options folder setting.

</topic>
