---
file_id: wp-0362-sourcebook-calendar-refinement
file_kind: refinement
updated_at: 2026-12-05
---

<topic id="scope" wp="WP-0362">

# Scope

Packet 6 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery table row 6: "Calendar, candidates, vault read, placement, attachments | Vault unchanged; no placement on a candidate | Needs 5"). Thin order 0, 1, 2, 3, 8, 4, 5, 9, 6, 7: packets 5 (WP-0361) and 9 (WP-0365) are DONE and committed (82a82a6); this packet places packet 9's pictures by a repeatable "attach from batch" step; packet 7 (WP-0363, colours) follows and then G1, stop 1.

Operator request (2026-12-03): "we create a calender. place every public known event, show, appearence, photoshoot, undisclosed, on a timeline. then we start digging every website, social platform and hub and fan community." and "new features i wanted to have for a while now is have a callender where we can note down announced appearances, event name location, time etc. so we can plan ahead an start digging or catch up."; later "the calender idea sticks, all older plans are abandonned. and we restart scrapejobs or restructure existing to comform with the new methods your teams proposes."; plan approved "All defaults" plus O2 to O5; 2026-12-05 "commit and continue" (relayed by the lead).

What the packet does (contract `WP-0362_SOURCEBOOK_CALENDAR_v1.json`):

- A host split first: engine-free safety-copy code moves from the host (4,398 of 4,400 lines) into voxvulgi_journal, proven on its own (A02).
- New crate `voxvulgi_calendar`; the kernel gets the vault's time shape with two day bounds (A01, A06).
- Events: typed in, from job 0007's lists, from the notes vault; confirmed or unconfirmed; edit, delete, merge, all with Undo (A08).
- The Calendar tab, opened first: add line with live preview, rows with tiles and counts, year strip (size only), event page, Show all, keys with buttons, 800x600 (A07, A11, A12, A39).
- Job 0007's 456 events and 43-row index, preview first, operator-started, unconfirmed, rerun adds 0, nothing written in the job (A13 to A15, A45).
- The notes vault read through three files only, never written, five status words (A16, A17, A45).
- Placement by upload date on confirmed events only; "By date" until yes; unlink; sync triggers; no placement on a candidate (A18 to A22).
- "No event yet" for books and brought-in batches with the nearest event and one-click placing; attach from batch (A23 to A25).
- Attachments: a link or a screenshot by Ctrl+V, stored by scrape id, no text reading (A26).
- Gallery filters by event, date range and place; captions and the viewer's event, when, where (A27).
- Eight journal kinds with repair, Check now, restore and vv; G3 over 26 kinds (A28 to A32).
- Manual topic 5 "Calendar"; interface left for packet 7's colours (A36, A46).

Non-goals: colours, walks, "Dug" (packet 7); agent suggestions (packet 15); writing the vault; month grid, side rail, compare; reading text from screenshots or pasted text; opening links; automatic placement by download date or by title date (operator question 2); notes on events; notifications and the New tab; recurring events; ICS; any fetch; any write under the job or the vault; removing pictures; age computed or filtered; any engine file.

Invariants: CLAUDE.md user data preservation (the job and the vault are read only; nothing deleted); database-first startup and shutdown order (VV-STARTUP-001 to 004, VV-DBRUNTIME-005); scrape-id names only (O3); version 0.2.1 and `BUILD_CHANGELOG.md` unchanged; no drive letter in product code; nothing committed until the operator asks; the standing rule binds every microtask.

Operator smoke at the next stop (G1 comes after packet 7; the lead may fold this into it): open Sourcebook (opens on Calendar); set "Your notes folder"; type "summer fansite meetup 14 dec seoul" and check the chips, Save, Undo, Save again; Show all; bring in job 0007's events (preview, then Bring in events); press "Confirm the 182 from the authority list"; Brought in > Attach to events…; open one event, paste a screenshot and a link; open "No event yet", place one group; filter the gallery by that event; open a picture and press "Yes, this event". The agent then checks read-only: event counts against the preview, the job's listing hash, the vault's listing hash, no by-date placement on an unconfirmed event.

</topic>

<topic id="current-state" wp="WP-0362">

# Current state (read 2026-12-05, `main` at 82a82a6, working tree clean)

## Job 0007's event lists (read-only; commands below)

Task folder `D:\Projects\Image_sourcing\lora_avatar_test_0007\task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8`.

- `assistant_workspace/notes/event_registry.jsonl` (479,523 bytes, SHA-256 prefix 2e3e0b00f37e47d0): 456 rows, 0 unreadable, 18 keys on every row (event_id, date_start, date_end, era, event_type, title_kr, title_en, venue, city, have_photos, photo_count, n_fansites, fansites, caption_sample, label_status, label_source, source_evidence, coverage_status).
  - label_source: authority 182, caption 184, none 90 (label_status needs_label 90): the plan's split, verified.
  - Dates: 453 'YYYY-MM-DD', 3 'YYYY-MM' (all authority: a fansign 2024-12, a fan meeting 2026-04, a festival 2026-05); date_start equals date_end on every row; first 2007-09-23 (a birth/origin row, authority), last 2026-06-08; years 2024: 38, 2025: 267, 2026: 140, earlier 11; 0 rows after today; at most one row per day; event ids unique ('evt_YYYYMMDD_NNNN', 3 'evt_YYYYMM_NNNN').
  - event_type: 77 values; most common unlabeled_photo_cluster 90, fansign 80, sns_or_event_from_caption 69, music_show_performance 61, public_sns 23, airport 21, university_festival 12.
  - Names: authority rows all have a title; caption rows hold raw fan captions (Hangul, hashtags, a t.co link; one caption is only a URL); title_en empty on 274, title_kr empty on 213; venue and city set on 49 rows. Row 456 is another group's (CUTIESTREET) airport day from a caption: the list holds at least one non-target event.
  - have_photos true 418 (authority 144, caption 184, unlabelled 90); photo_count sum 10,285; rows up to 3,032 bytes (mean 1,049).
  - Typed-strings risk: date_start and date_end on 453 rows are 'YYYY-MM-DD' strings.
- `logs/<task>.public_event_index.jsonl` (60,922 bytes): 43 rows, 17 keys (created_at, dataset_id, event_date, event_date_token, event_id, event_label, event_type, known_risks, local_media_counts, next_probe_action, run_id, search_terms, source_families, source_links, target_specificity, task_id, updated_at). 39 rows carry event_date on 31 distinct days, every one a registry day (5 rows on 2025-04-06); 4 rows have no event_date: 2 carry YYMMDD in the label (260314, 260404, both registry fan-meeting days), 2 are not events (a fansite account inventory, a Chinese fan-archive lane). Rows up to 4,393 bytes; created_at and updated_at are RFC 3339 strings (typed-strings risk).
- Also read (event lists, not imported): `_filtered_events.json` 132 rows (a filtered copy of the registry), `logs/<task>.activity_timeline.jsonl` 150 rows (date_precision day 148).
- Not read: media_items (WP-0365 already holds its claim days in sb_capture), media_events, the screen-grab ledgers, cookie files (names filtered out of every listing).

## Notes vault (read-only)

- Timeline project root: `D:\Obsidian\IS_main\4 - World_Building\Characters` (vault root `D:\Obsidian\IS_main`). `timeline-maintenance.yaml` (872 bytes): version 1, timezone Europe/Brussels, event_log timeline-data/event-registry.jsonl, planned_log timeline-data/planned-events.jsonl, plus nine other store paths.
- Notes: 16 `Timeline.md` (Itzy 5, IVE 6, Odd Youth 5: KANIE, MAIKA, MYAH, SUMMER, YE-EUM), 24 `.md` files under the project root (16 timelines, the character sheet and story notes). SUMMER's Timeline.md: frontmatter (file_id, file_kind kpop-member-public-activity-timeline, group, member, roster_status, coverage_start, coverage_end, last_checked_at, aliases, tags) and generated regions between `<!-- KTL:BEGIN VERIFIED-TIMELINE -->` and `<!-- KTL:END ... -->` with 2 artifacts (2024-10-27 art film, 2024-11-08 Music Bank).
- `timeline-data/event-registry.jsonl` (15,546 bytes): 5 lines, 5 occurrences, all occurred-verified, operation verify (Itzy 2, IVE 2, Odd Youth 1: "Music Bank — THAT'S ME", 2024-11-08, Asia/Seoul, date precision, participants the five ODD YOUTH member ids). Time shape `temporal.start {basis, confidence, precision, timezone, value}`; location `{basis, city, confidence, country, evidence, precision, region, status, venue}`.
- `timeline-data/planned-events.jsonl` (12,408 bytes): 4 lines, 2 occurrences (ITZY 5th Fan Meeting, Olympic Hall, Seoul, 2026-08-08 18:00+09:00 and 2026-08-09 17:00+09:00), each sequence 1 'confirmed' then sequence 2 'occurred-awaiting-proof'; schedule.start precision minute.
- Other stores, not read by this packet: artifact-registry.jsonl 5.49 MB, source-registry.jsonl 3.40 MB, candidate-facts.jsonl 45 KB, activity and series registries empty, YAML state files, planned-events.md and projection-receipt.json (projections).
- Timeline skill `maintain-kpop-member-timelines` (C:\Users\Ilja Smets\.claude\skills and .codex\skills; read only): single canonical writer, append-only ("never rewrite prior facts"); KTL-RULE-011 "A passed scheduled date does not prove occurrence or participation."; status ladder (rules.yaml event_transitions): announced, tentative, confirmed, changed, postponed, cancelled, reinstated, occurred-awaiting-proof, occurred-verified, corrected, unresolved; time_precisions: year, month, date, minute, second, approximate, range, not-published; id patterns KTL-GRP-, KTL-MBR-, KTL-OCC- plus 20 hex.

Commands run (all read-only; reading may update last access times, which every listing hash in this packet excludes):

```text
ls -la <task>/assistant_workspace/notes | grep -v -i "cookie\|credential\|token\|auth"
ls -la <task>/logs | grep -v -i "cookie\|credential\|token\|auth"
python -I ev.py, ev2.py, ev3.py, ev4.py <task>   (stdlib json, re, collections, hashlib; scripts in the session scratchpad)
  read in full: event_registry.jsonl, public_event_index.jsonl, _filtered_events.json, activity_timeline.jsonl
ls -la "<vault project>" "<vault project>/timeline-data" "<vault project>/Odd Youth" "<vault project>/IVE" "D:/Obsidian/IS_main"
cat "<vault project>/timeline-maintenance.yaml"
find "<vault project>" -name Timeline.md -not -path "*/.obsidian/*" | wc -l    (16); find ... -name "*.md" | wc -l (24)
python -I vault.py, vault2.py "<vault project>"   (event-registry.jsonl, planned-events.jsonl, Odd Youth/Characters/SUMMER/Timeline.md)
sed/grep of ~/.claude/skills/maintain-kpop-member-timelines/{SKILL.md, references/rules.yaml, references/schemas.yaml}
```

## Code (82a82a6)

- Sizes (workspace rules count): voxvulgi_sourcebook 4,605; host 4,398 (limit 4,400); voxvulgi_subjects 4,348; voxvulgi_journal 3,959; voxvulgi_restore 3,820; voxvulgi_annotations 3,334; voxvulgi_adopt 3,249; voxvulgi_kernel 1,793; voxvulgi_tiles 1,775; voxvulgi_handoff 889; vv 556.
- Host: `registry.rs` chains voxvulgi_sourcebook's and voxvulgi_adopt's descriptor tables and dispatches the adopt prefix to `adopt.rs` (88 lines implementing AdoptHost): the pattern this packet follows. `journal_service.rs` (580) and `binding.rs` (182) hold engine-free functions (sha256_file, copy_and_verify, allowed_root, ensure_store_id and others): the split's candidates. `gallery.rs` calls `resolve_source` before paging.
- voxvulgi_sourcebook `Filters { tag_ids, album_id, subject_id, source_key, source_items }`; the source path pages a list like Find: the event filter reuses it.
- voxvulgi_subjects `BookRow { upload_at_ms, item_created_at_ms, in_book, hidden_in_book, ... }`, index idx_sb_book_item_subject, `names_title` (the matching rule for "title names the event").
- voxvulgi_adopt: `shelf.rs` keyset over (batch_id, lane, claim_day, item_id); `claims.rs` claim_day and the YYMMDD token rule; `fs.rs` JobFs trait with an allowed-open table.
- voxvulgi_kernel `time.rs`: "Vault time shapes and date bounds arrive with WP-0362." `journal_entry.rs`: 18 value kinds.
- Frontend: tabs gallery, subjects, brought_in; `NoEventYetShelf.tsx` day headers with "Select this day".
- Lockfiles hold chrono, regex, base64, uuid, sha2, hex; no YAML crate. This packet adds no registry package.

## Asset repository (read-only)

`D:/Projects/LLM projects/.assets/assets`: local `codex/handpick` at 388f29fb, behind 2; `git fetch origin` on 2026-12-05 moved `origin/codex/handpick` to ca217afd (not pulled). `git grep` on origin by behaviour (quick add, date parse, natural-language date, calendar, timeline, obsidian, vault, frontmatter, ics): no asset owns date parsing, a calendar, an Obsidian reader or event storage; hits are governance text, Ferric_Forager spec prose, `Notes/handshake_wikilink_semantics` (Obsidian wikilink title matching, not frontmatter or JSONL) and `hsk-studio-chronicle` (property patches, not a calendar). Nothing is adopted. The quick-add parser and the vault reader are VoxVulgi-specific (subject names, Korean date tokens, the timeline skill's store shapes); if a second app needs either, it moves to an asset then. The create-assets bootstrap was not run (read-only brief); per [GLOBAL-ASSETS-001] MT-02 runs it once before writing the parser and the vault reader and records the result, because the catalog moved since this read.

</topic>

<topic id="research" wp="WP-0362">

# Research basis

## Sources checked

| Area | Source | What it says, as used here |
|---|---|---|
| Quick add | [Google Calendar API events.quickAdd](https://developers.google.com/calendar/api/v3/reference/events/quickAdd) and a search for Quick Add help | One text string becomes an event; Google publishes no grammar; third-party pages note limits with complex relative phrases. Taken: one line, a preview before save, refusals instead of guesses. The Quick Add help page fetched (support.google.com/calendar/answer/72143) did not describe Quick Add. |
| Smart dates | [Todoist: introduction to dates and time](https://todoist.com/help/articles/introduction-to-dates-and-time-q7VobO) | The recognised date is highlighted in the field and saved with the task; clicking a highlight unhighlights it; "Friday" is the next Friday, "next Friday" the one after; words like "monthly" misfire. Taken: chips with ×, weekday rules, preview before save. |
| Date parser crates | [chrono-english src/lib.rs](https://raw.githubusercontent.com/stevedonovan/chrono-english/master/src/lib.rs) (source), [dateparser docs](https://docs.rs/dateparser/latest/dateparser/) | chrono-english: absolute, day-month and month-day, UK/US numeric dialects, weekdays with next/last, times, durations; "no attempt at full natural language parsing"; depends on chrono and scanlex. dateparser: many fixed formats to DateTime<Utc>, local zone default, no natural language, no ambiguity rule stated. Taken: their form lists as the table's model, day-first numerics, no crate (chrono and one date per string; no who/where split; no YYMMDD). interim's README answered 404; two_timer not fetched: both UNVERIFIED and not needed. |
| Date precision | [EDTF (Library of Congress)](https://www.loc.gov/standards/datetime/) | Level 0: day, month, year and intervals; level 1: X digits, ?, ~, %, open intervals; level 2: more. Taken: confirms the vault shape's year/month/date/range map one to one onto EDTF level 0; EDTF stays rejected because no producer sends it and the vault already has its own shape (decision dates). |
| Vault conventions | [Dataview: adding metadata](https://blacksmithgu.github.io/obsidian-dataview/annotation/add-metadata/), the timeline skill (local, read only) | Dataview reads YAML frontmatter and inline fields; ISO dates become dates. The timeline skill makes the JSONL logs canonical and Timeline.md a generated projection with a single writer. Taken: read the logs, never the notes; never write. |
| Photo apps and dates | [Immich timeline.service.ts](https://raw.githubusercontent.com/immich-app/immich/main/server/src/services/timeline.service.ts) (source), [Immich v1.82.0 release notes via search](https://github.com/immich-app/immich/releases/tag/v1.82.0), [Immich discussion 7654](https://github.com/immich-app/immich/discussions/7654), [Apple Moments (community doc)](https://discussions.apple.com/docs/DOC-9602) | Immich groups by time buckets of the local date taken, falling back to file dates when EXIF dates are missing, which users report as wrong dates; Apple's Moments are automatic by time and place and cannot be named or influenced. Taken: group by date with the basis shown ("uploaded", "date in the title", "downloaded"); never place silently by a weak date; named events stay the operator's. The bucket code lives in the repository layer (not read). digiKam's date-view page answered 404. |
| Fan schedule sites | [KPOP Official Asia schedule](https://kpopofficial.com/schedule/asia/), search results for Soompi tour masterlists | A list of rows by date with poster, event, venue and city; past and upcoming as tabs; times with "KST" on comeback rows. Taken: a list, not a grid; a "Coming up" block and past rows; KST shown with the operator's time. kpopping (403) and Fandom (402) were refused in packet 0 and not retried; dbkpop not found by search. |
| Paste | [web.dev: How to paste images](https://web.dev/articles/clipboard/paste-images), [W3C Clipboard API and events](https://www.w3.org/TR/clipboard-apis) | The paste event's clipboardData.files gives image files synchronously without a permission prompt; navigator.clipboard.read asks for permission on first use. Taken: the paste event only. WebView2 behaviour for paste is UNVERIFIED by any source found; spike U5 is proven by A26 on the hidden app. |
| Tauri 2 IPC | [Tauri 2: calling Rust](https://v2.tauri.app/develop/calling-rust/) | A command can take raw bytes through tauri::ipc::Request (InvokeBody::Raw); no maximum size documented. Rejected for this packet (needs a shell command, not reachable over the bridge); the registry carries base64 parts instead (decision attachments). |
| Repo | WP-0365 and WP-0361 contracts, proof summaries and defects | Typed strings, uuid-shaped ids, D2 one save per picture, repair read-back, retired records, book index without Sort, interface answers, 800x600 layouts. |

Blocked or thin: Google's Quick Add grammar is unpublished; interim's README 404; digiKam date view 404; WebView2 paste behaviour has no source and is proven by the packet itself; no fan-calendar site's source code was inspectable. Not confirmed by any source: the speed of 160 base64 parts through the registry (A26 measures it); how many of job 0007's brought-in pictures carry a claimed day on a registry day (the real bring-in has not happened; the operator's attach-from-batch preview gives it).

## Patterns taken

- One line with a visible, correctable reading before save (Todoist, Google Quick Add).
- Weak dates shown with their basis, never applied silently (Immich user reports, Apple Moments).
- List by date with an upcoming block, both time zones on Korean events (fan schedule sites).
- Canonical logs read, projections ignored, one writer respected (timeline skill, Dataview conventions).
- Paste event for pictures, no clipboard permission (web.dev).

## Rejected options

- A month grid and calendar libraries; a JavaScript or crate parser; an LLM parser.
- EDTF as the storage shape; chrono or a zone database in the crates.
- Index rows as separate events; importing the activity timeline.
- Writing the vault; reading Timeline.md; YAML parsing of rosters.
- Placing by download date or title date automatically; placing on candidates; deleting withdrawn placements.
- Screenshots as library items; a raw-body Tauri command; reading screenshot text.
- Event code in voxvulgi_sourcebook or the host; raising the host limit.

## Selected approach

The contract's decisions lead, split-first, crates, skeleton-first, dates, event-model, typed-strings, quick-add, calendar-view, year-strip, packet-7-interface, event-page, confirm, job-import, vault, placement-by-date, no-event-yet, attach-from-batch, attachments, gallery-viewer, sourcebook-list, journal-kinds, repair, restore, vv, pacing-and-saves, schema, interface-answers, ui-ids, manual, earlier-tests, fixtures, real-data, rollback-check and memory-gate.

## Validation plan

Pure unit tests in voxvulgi_calendar and voxvulgi_kernel (parse table, when table, by-date table, journal-order no-candidate test, recording JobFs and VaultFs, staging, repair read-back, restore planners, counting fake port); journal, vv and restore tests; voxvulgi_sourcebook list-filter tests with a size report; host store tests on the pinned server (typed-strings probe, EXPLAIN without Sort, 1,000-event paging, budgets, counting port, refusals, answer fields, real register path for a J1 batch); jsdom tests at 800x600 and 1280x800 with an injected clock; then the governed core build and hidden-app proofs P01 to P20 on fixtures E1, E5, V1, L1 with independent reads, the G3 drill over 26 kinds, the rollback check, and read-only runs against the real job 0007 and the real notes folder.

</topic>

<topic id="red-team" wp="WP-0362">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| Vault written | A refresh, a temp file or a lock file lands in the operator's notes | VaultFs has no write method; source test for write calls in vault.rs; listing hash of the whole notes folder before and after on V1 and the real vault (A16, A45) |
| Wrong vault files read | The reader globs the vault, opens Timeline.md notes or .obsidian config | Fixed three-file table; paths from timeline-maintenance.yaml must stay inside the folder without '..'; recording VaultFs with decoys (A16) |
| Job written or credentials opened | The importer opens cookie files or writes a report in the job | Fixed two-file table; cookie/credential/token/auth names refused; decoys; listing hash; no report file (A13, A14) |
| Placement on a candidate | Sync or attach from batch writes by_date on an unconfirmed or retired event | Planner refusal in the same read; journal-order test; store query after every proof step (A19) |
| Unlink removes too much | An item in two sources loses its placement, or confirmed placements vanish | Sync diffs only upload_date by_date rows; confirmed and rejected untouched; two-source fixture (A20) |
| Rejected comes back | "Not this event" is undone by the next sync or attach | Rejected rows are terminal for automatic paths; test (A22) |
| Disk hammering (WP-0365 D2 class) | One save per event, placement or picture during import, sync, attach or place | Chunked saves per decision pacing-and-saves; trace max_hold_ms; counting port; scale proof (A33) |
| Gate held long | Title reads, hashing or file work inside the save gate | Reads and file work before the save; gate covers one chunk commit; holds under 250 ms (A33) |
| Typed strings (WP-0372 open) | A name like "2025-06-21" or a link "mailto:x" is stored as a datetime or record id and read back changed | '~' guard for free text; JSON texts for lists and raw rows; integers for days; round-trip probe on the pinned server (A09) |
| Uuid-shaped ids | Subject and item ids come back as uuid values and miss rows | Normalise on read; bind in the written form; 64-hex keys for own ids (A10) |
| Repair misses a field (WP-0364 D1) | A field not read back voids lines at restart | Per-kind read-back test; restarts after every action group (A28) |
| Journal growth | Raw rows and 11,000 placement lines slow startup repair | Tail from the segment end; raw cut at 32 KiB; repair time measured after E5 (A28) |
| Paging repeats or skips | Many events or placements share a day | Keyset with event_id or item_id last; 1,000 same-day test; EXPLAIN without Sort (A11) |
| Retired shown (WP-0361 D1 class) | Deleted or merged events appear in lists, strip, nearest or sync | Every read filters state active; tests and proof (A08) |
| Wrong year or zone | "14 dec" lands a year off; a KST 00:30 upload falls on the wrong day | Nearest-occurrence rule with the preview; offset tables; KST-midnight cases (A06, A07, A18) |
| Ambiguous line saved wrongly | Two dates or no date saved as something | Refusal sentences; Save disabled; preview equals saved fields (A07) |
| Non-target events | Another group's events from the old list or vault attach to Summer | Imports arrive unconfirmed; one-by-one confirm for caption rows; vault matching per member id (A15, A17) |
| Bulk confirm too wide | 456 events confirmed in one click | Bulk only for authority rows and only on the import line (A15) |
| Screenshot problems | Huge paste freezes the window; wrong type stored; a file named by event | 10 MiB limit; parts of 64 KiB; sniffed types only; scrape-id name; name scan (A26, A41) |
| Staging left behind | Abandoned uploads fill the data disk | Hourly TTL; startup sweep of own attach-*.part names only (A26) |
| Pictures named by events | An attachment or export path carries an event name | Store layout only <3 hex>/<64 hex>.<type>; name scan (A41) |
| Host or sourcebook grow past limits | The packet breaks the size rules | Split first with its own proof; budgets; MT-03 net-zero check; stop and report (A02, A03) |
| Layout at 800x600 (WP-0360 D1, D2) | Add line, strip or event page pushes the list off screen | Fixed heights; strip collapsible; jsdom layout tests; hidden snapshots judged (A39) |
| UI reads missing fields (WP-0360 D9) | A field the UI reads is not answered | Contract tests both sides (A35) |
| Agent imports on the operator's app | An injected instruction starts the real import | Window-only start on installed profiles (A14) |
| Rollback refuses journal | The WP-0365 build meets eight new kinds | Unknown kinds tolerated since WP-0361; proof (A38) |
| Proof touches live data | A script writes the operator profile, the job or the vault | Scripts refuse %APPDATA%\com.voxvulgi.voxvulgi, D:\Projects\Image_sourcing and the notes folder for writes; listings identical (A41, A45) |
| Version drift | A build bumps the version | -ExpectedVersion 0.2.1; hashes before and after (A42) |
| Other agents' edits | Shared files changed by another packet | Precondition git status; stop and report (A44) |
| Only 22 % of items dated | The operator expects most videos on events after linking | Manual and help sentence with the numbers; title-date and download-date groups on "No event yet" with one-click placing; operator question 2 |

</topic>

<topic id="open-decisions" wp="WP-0362">

# Open decisions (defaults used until the lead or operator says otherwise)

1. **Operator question 1: default time zone.** Default: Seoul (KST) for events typed without a zone or city, with your own time shown beside it; also used for placing by date when an old or notes event has no zone. Alternative: your computer's zone.
2. **Operator question 2: title dates.** About 1,035 of Summer's undated videos carry a date in their title. Default: not placed automatically; grouped by that date under "No event yet" with one-click placing. Alternative: placed like uploads (same day only), marked "By date" until yes.
3. **Limits.** 10 MiB a pasted picture, 20 attachments an event, 2,000 items a one-click place, 20,000 items a filter or shelf, 50 events and 200 placements a save, 60 minutes to approve, nearest event 7 days before and 2 days after. Keep until real numbers.
4. **Notes on events.** Deferred; attachments and old rows hold context. Alternative: packet 7.
5. **Agent-suggested appearances.** Packet 15; origin 'agent' reserved.
6. **Repo authority text.** None.

</topic>
