---
file_id: sourcing-manager-planning-20261203-round-3-architecture-delivery
file_kind: research_report
updated_at: 2026-12-03
role: modular-architecture and delivery planner
round: 3
---

<topic id="decisions" summary="Final decisions of this role">

# Decisions

1. **Thirteen packets, WP-0356 to WP-0368**, in two orders chosen by one measured number (M4).
2. **Bridge holes close in packet 2**, before the first Sourcebook command exists (M5). Seats are a separate packet before agent commands.
3. **Existing archivers become sources in Milestone 1 (M1)** through read views only: no fetch code.
4. **"Milestone 2 edits only the crawler file" is withdrawn (M6).** The capture sequence needs hooks in two engine files plus the new port file.
5. **The clock is the existing 60-second subscription scan** (`surreal_trial_workers.rs:754-777`; `surreal_trial_images.rs:172-200`, due rule `:306-311`). A public Sourcebook source is stored as an image subscription, which already has interval, page cap, delay, stop and resume. No new timer. Limit: the scan runs only while queue workers run and auto-sync is on (`:175`), never in Safe Mode.
6. **Saves never run on the window thread (M10):** the generic command uses the existing blocking-worker helper (`surreal_desktop_mode.rs:341-348`).
7. **First engine extraction is the crawler**, once WP-0351 and WP-0354 are `DONE` and gate G4 has passed.
8. Five crates at Milestone 1, seven at version one, nine after Milestone 3.

</topic>

<topic id="packet-list" summary="Final ordered packets with visible result, proof, needs, gate, rollback">

# Packet list

Standard proof (S), as in round 2: isolated headless profile, command then independent row read, audit, snapshot, dump, governed core build; manual text in the same packet.

| # | Packet | Operator sees | Proof beyond S | Needs / gate | Rollback |
|---|---|---|---|---|---|
| 0 WP-0356 | Decisions, spec section, mock-ups of reachable states, spikes | Illustrated plan; the library's picture count | Evidence file per spike | G0 | Worktree discarded |
| 1 WP-0357 | Gallery on library pictures and videos: grid, viewer, slideshow; today's thumbnails; no crate, no table | A real gallery | Fixture media inside the profile; big page untouched | S1, S2, S4 | Revert page |
| 2 WP-0358 | Bridge holes closed: token on navigate, snapshot, dump; no wildcard origin; Origin and Host check; body cap; repo authority text and documented flows updated | "Agents cannot move your screen" | Each old hole replayed and refused; documented flows pass with the token | — | Revert |
| 3 WP-0359 | Tags, notes under the picture, hide; journal; tile cache; four crates, store port, registry, schema step | Tag, note and hide on a picture and a video | Fake-store tests; Safe Mode write; second start; journal replayed into an emptied profile copy gives the same rows; suggested tag absent from search (M7); window responsive during a forced 60 s lock hold | 2, S3, S5, S6, S7 | Revert touch points; tables inert |
| 4 WP-0360 | Subjects and the book; link an archived channel or account to a subject (M1) | Karina's book fills from her linked accounts | Linked pictures and videos appear with no fetch; unlinking changes the book only | 3 | Drop prefixed tables |
| 5 WP-0361 | Calendar: events, quick add, old event lists as candidates, vault read; items placed by upload date, marked "by date" | Timeline with small pictures on rows | Vault files byte-identical; re-import adds nothing | 4 | Delete import batch |
| | **Milestone 1, gate G1** | | | | |
| 6 WP-0362 | Recovery: restore the journal into a fresh app; standalone rebuild; "Make a readable copy" | A restored book; a readable folder | Drill: fresh profile, import, same counts, notes, tags and events; rebuild with no database | 3 | Additive |
| 7 WP-0363 | Adopt job 0007 stills from its ledgers (three folders, about 5,300 files) | Old pictures; "No event yet" shelf; mismatch report | Dry run; only ledger-named files read; zero writes under the job root | 6, G3, S11 | Delete batch and links |
| 8 WP-0364 | Seats: narrow permission, limits with numbers | What each seat may do | A seat refused outside its two command families | 2 | Revert |
| 9 WP-0365 | One source end to end: capture sequence, crawler fixes on by default (M11), pacing, guard, colours; a finished archiver refresh counts as a walk | Press Dig; pictures arrive; colours change | Fixture: crash after each of three steps recovers; one proof per crawler fix; second find recorded; three slices with no bridge call; operator image job runs between slices; one bounded live canary | 5, 7, G2, S8, S9, S10 | Hash naming off outside Sourcebook runs; drop walk tables |
| 10 WP-0366 | "While you were away", waiting sentences, pause, Dig deeper | The landing screen | Zero navigate calls by a seat | 9 | Revert screen |
| 11 WP-0367 | Two more sources; direct-link hand-in with its page (M12) | Three sources on one event; handed-in links fetched and credited | A link on a refused host parks as out of reach | 9 | Remove profiles |
| 12 WP-0368 | Agent tasks, commands, client, manual chapter; proposed sources test-walked (M8) | Agent opinions marked on pictures | Commands equal manual entries; a proposed source changes no colour | 8, 11 | Revert commands |
| | **Milestone 2 = version one, gate G4** | | | | |

**The rule that picks the order (M4).** Spike S1 counts still pictures in the live library. At or above workflow's threshold (my default: 1,000) the order is as listed. Below it, packets 6 and 7 move directly after packet 3; adopted pictures wait without subject or event, and placement re-runs, repeatably, when packets 4 and 5 land.

**Gates.** G0: name; store, tile and journal locations; S1 and S2 results; start beside the open packets. G1: the operator has used Milestone 1. G2: WP-0351 is `DONE`; risk statement given; three sources answered politely (S10). G3: packet 6 drill passed. G4: which Milestone 3 packet comes first.

</topic>

<topic id="packet-zero" summary="Spikes with pass values">

# Packet 0 spikes

Spike code lives in a throwaway worktree (`VoxVulgi_wt_spikes`, branch `spike/wp-0356`, never merged). Kept: one evidence file per spike in the packet's proof folder. S1, S2 and S4 finish before packet 1's contract; the rest before the packet that names them.

| # | Measured | Passes when | If not | Owner |
|---|---|---|---|---|
| S1 | Still pictures in the live library (one read command) | Number recorded | Picks the order | workflow |
| S2 | Snapshot of a 200-tile grid in a hidden window | 95% of tiles show pixels | Tiles stay data addresses | UI |
| S3 | Profile copy under a running crawl and refresh | 95% of single saves under 300 ms; a 200-row chunk holds the lock under 250 ms; filtered count at 3 million rows under 500 ms | Lock decision reopens; totals leave the gallery | runtime |
| S4 | Today's thumbnail path | First 30 tiles within 3 s | Packet 3's tile cache moves into packet 1 | UI |
| S5 | Empty crate consumed by the engine | Inherited fields resolve; both lockfiles differ by local packages only | Explicit version pins | architecture |
| S6 | Two starts with one added table and index | No startup error; start no more than 2 s slower | Schema step redesigned | architecture |
| S7 | Tag tables: live counts; a suggestion row | Search does not return it | Suggestions in an `sb_` table | data model |
| S8 | Capture sequence prototype on a fixture | Fits the two files below in about 150 changed lines; existing image tests pass with defaults; crash at each step recovers | A walker outside the crawler; packet 9 grows | architecture, runtime |
| S9 | Hidden app, no bridge calls | Three slices complete from the scan alone | Smallest new tick | runtime |
| S10 | One polite request per candidate source | Three answer with the expected marker | Fallback order | acquisition |
| S11 | Existing file to library item without a copy; 1,000 hard links | No copy; links hold | Copy; store location changes | data model |

</topic>

<topic id="engine-hooks" summary="M6: hooks the capture sequence needs, by file">

# Engine hooks for the capture sequence

Sequence: staging → hash → journal → rename to hash name → database.

| File | Hook | Why (read in source) |
|---|---|---|
| `image_batch.rs` | Request options with defaults (`:133-142`); hash-named path replacing `<host>/images/<stem>_<12 hex>` (`:446-451`, `:1787`); staged write with flush before rename (`:1878-1900` writes the final path directly); one defaulted trait method between staged write and rename (`:199-215`); the six fixes of M11 | Bytes are in memory and the hash is known before any write (`:1730-1735`); no staging exists |
| `surreal_trial_images.rs` | Trait method calls the journal sink; page link stored (`:683` discards it); existing-path throw becomes "second capture recorded" (`:699-701`); a known picture refused before download reports its second find (`:613-636`) | The one database write stays here: item, provenance, lineage under the lock (`:698-719`) |
| new `sourcebook_port.rs` | Store port; typed errors; read views (items by job, items and upload dates by subscription, refresh outcomes); journal-sink registration; adoption wrapper; index on tag id | Keeps other engine files closed |
| `lib.rs`, engine manifest | One line each | — |

Not edited if S8 passes: `surreal_trial_workers.rs` (the store root rides on the existing named-folder rule, `:631-655`, so the path check at `surreal_trial_images.rs:687` passes unchanged), `surreal_trial_work_store.rs`, `jobs.rs`, `surreal_trial.rs`. Failed-job cleanup inside a shared folder is NOT_INSPECTED and belongs to S8. Sourcebook side rows are derived afterwards from lineage, repeatably. The journal line precedes the rename, so a crash never leaves an unexplained hash-named file.

</topic>

<topic id="milestone-three" summary="M13: packet outlines after version one">

# Milestone 3 outline

| Packet | Content | Needs |
|---|---|---|
| A | Main Media Library on the new gallery; `LibraryPage` split through a source-set helper for the 19 text-reading tests; tag fields on archiver pages; favourites into the store | WP-0354 `DONE` |
| B | Frames from library videos, CPU only: `voxvulgi_measure`; first new job kind and track (one edit to `Lane::claim`) | Cost-per-video-hour spike |
| C | Hand-off runs to Facial, decisions read back by sha256; the small Facial change | Manifest contract from the asset repository |
| D | Jobs 0004 to 0006 accepted pictures; job 0007 accepted frames | B's frames decision |
| E | Reading X | Operator's yes, named account, WP-0355 `DONE` |
| F | **First extraction: `image_batch.rs` (2,365 lines) becomes `voxvulgi_crawl`** | Trigger below |

**Trigger for F:** WP-0351 and WP-0354 are `DONE` and G4 has passed. The crawler goes first because version one already edits it and its only engine couplings are the error type and `PhysicalOutputGuard` (two uses, read). Method: copy into the crate, engine re-exports it, a fixture crawl gives a byte-identical manifest and identical rows, then the engine copy is deleted. Next: naming helpers, the process runner, then workspace unification as its own packet.

</topic>

<topic id="contradictions" summary="The thirteen contradictions, each resolved">

# The thirteen contradictions

1. "Only the crawler file": withdrawn; see the hook table.
2. Crash steps against "no engine hook": one sequence inside the crawler through one trait method; the engine's transaction stays the only database write; side rows are derived afterwards.
3. "No timer" against weekly walks: the existing subscription scan is the clock; the sentence becomes "no new timer".
4. Green mock-up: mock-ups show only states the first subject reaches (M2; UI draws).
5. Kind with no source: colour comes from walks of reachable sources only; "out of reach" and "no source known" are separate counts (M2; workflow owns the rule).
6. "Search tags and notes": the label becomes "Filter by tag"; notes are searched within the open view only.
7. "Two folders": three ledger-named folders, about 5,300 files; rejects arrive Hidden.
8. Event ids: the 43-row event index is imported with the 456-row list in packet 5; adoption attaches through it, then by date.
9. Upserts with a unique hash index: the record key is the hash and no secondary unique index is used, so no duplicate error can arise.
10. "Search already reads them": suggestions stay in an `sb_` table until accepted (M7).
11. Packet 1 "no crate" against a tile cache: packet 1 uses today's thumbnails; the cache arrives in packet 3's host crate unless S4 fails.
12. Videos in a book: the gallery shows video tiles and plays them through the existing preview path (packet 1, used by packet 4).
13. Gate G2: WP-0351 must be `DONE`; the "or" is removed.

</topic>

<topic id="appendix-g" summary="Final appendix text for the plan">

# Appendix G. Architecture (final text)

**Crates.** New code lives in small crates under `product/crates/`, in a workspace that leaves the three existing crates alone.

| Packet | Crate | Owns |
|---|---|---|
| 3 | `voxvulgi_kernel` | store port, typed errors, ids, dates, command descriptor |
| 3 | `voxvulgi_annotations` | tags, notes, hide |
| 3 | `voxvulgi_journal` | journal lines, replay, readable-copy planner |
| 3 | `voxvulgi_sourcebook_host` | the only crate naming the engine; tile cache; registration |
| 4 | `voxvulgi_sourcebook` | every Sourcebook record and write |
| 6 | `vv` | standalone rebuild; agent client from packet 12 |
| 9 | `voxvulgi_gates` | pacing, address guard, block classification |
| later | `voxvulgi_measure`, `voxvulgi_crawl` | frames; the extracted crawler |

**Rules.** A crate boundary is a transaction boundary. Only the host crate names the engine; a manifest test enforces it. A crate splits at about 5,000 lines. No build scripts.

**How it plugs in.** One engine file exposes the store port and read views. One command registry serves the bridge and one generic window command on a blocking worker. One schema step runs after the database is ready and works in Safe Mode. Saves take the existing write lock inside the port file.

**Existing archivers as sources.** Sourcebook reads a linked channel or account and never fetches it; its own lane keeps pacing and sign-in.

**Capture.** Staging → hash → journal → rename → database, inside the existing crawler through one trait method. Two engine files gain hooks; workers, work store and job files stay closed.

**Clock.** The existing 60-second subscription scan queues slices and re-walks, only while queue workers run.

**Beside the open packets.** Milestone 1 touches no hot engine file. Every touch point is its own commit. A proof runs only where the open packets' tests pass.

**After version one.** The crawler is the first code to leave the big engine crate, once WP-0351 and WP-0354 are done.

**Unverified.** Failed-job cleanup in a shared folder; workspace inheritance; queue priority between operator and Sourcebook image jobs.

</topic>
