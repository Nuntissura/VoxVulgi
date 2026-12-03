---
file_id: sourcing-manager-planning-20261203-round-2-synthesis
file_kind: plan_draft
updated_at: 2026-12-03
round: 2
status: draft_v2
authority: none (planning input; code and governance files are canonical)
supersedes: round_1/SYNTHESIS.md
---

<topic id="for-you" summary="Part 1: what you get, in what order, what it looks like, what it will not do yet">

# Part 1. For you

**What you get.** A new page in VoxVulgi, working name Sourcebook. Each subject (an idol today; a performer, a fashion house or a studio later) gets a book: pictures, a calendar, and an honest record of where VoxVulgi has looked.

**What you will see, in this order.**

1. A real picture gallery on the pictures VoxVulgi already has: grid, large dark viewer, next and previous, slideshow, favourites.
2. Tags, and notes you write directly under the picture. They also work on videos.
3. Subjects: "Karina's book". Put pictures and videos you already downloaded from YouTube, Instagram and TikTok into a book. Hide junk with one key.
4. The calendar: past events and announced ones, with a one-line add that forgives sloppy typing. Put pictures on events. The old job's list of 456 events arrives as "unconfirmed", to confirm in bulk.

Up to here nothing is downloaded, so nothing can get blocked.

5. A safety copy of everything VoxVulgi knows, and a button "Make a readable copy" (folders named by person and event).
6. The old job's accepted pictures (about 5,300) appear in the book.
7. A Dig button. VoxVulgi itself walks three public sites from first page to last, slowly, and puts new pictures on the right events.
8. "While you were away": one screen saying what was found, what waits for you, what is probably incomplete.

```text
PICTURES
+------------------------------------------------------------------------+
| Sourcebook:  [ Pictures ]  Calendar   Subjects                         |
| Showing: [Karina v] [Any event v] [Tag v]   (Favourites) (Hidden)      |
| Search tags and notes____     Size --o--     Slideshow     87 pictures |
| [img] [img] [img] [img] [img] [img]                                    |
| [img] [IMG] [img] [img] [img] [img]    caption line if a note exists   |
| 3 selected | Favourite  Hide  Tag [____]  Add to event          | Undo |
+------------------------------------------------------------------------+
VIEWER (fills the window, dark)
| [<]                      large picture                       [>]  [x]  |
| Note: [ write here; saves by itself_______________________________ ]   |
| Tags: (outfit: red gown x) (shot: full body x) [+ add]                 |
| From: Karina > MMA red carpet > source > open page                     |
| [Favourite] [Hide] [Rest of this post] [Everything from this source]   |

CALENDAR
| Add: [ karina 14 dec mma seoul____ ]                                   |
|      Who [Karina] What [MMA] When [14 Dec 2026] Where [Seoul]   Save   |
| 2024 ..o..O..o...o.O.....o..O...   O many  o some  . none  * announced |
| 2026 ..o..O..o...o.O..[today] *  *                                     |
| Tomorrow   MMA red carpet   Seoul 19:00 (11:00 your time)   announced  |
| 2024-11-30 MMA red carpet   Seoul                           87 pictures|

WHILE YOU WERE AWAY                                 since yesterday 22:10
| VoxVulgi walked 14 sources and found 212 new pictures for 9 events.    |
| 3 events are now Dug, 5 Partly. 1 thing is waiting for you.            |
| ! Waiting: this site refused us; next try 14:20.                       |
| (green) MMA red carpet   Dug, 3 sources   12 -> 87   [img][img] [See]  |
| (amber) Airport GMP      Partly: fan accounts not dug yet [Dig deeper] |
| I found one you missed: [ paste a link________ ]                       |
| How thorough: ( Quick ) (*Normal*) ( Everything )  [Pause all] Details |
```

**How "dug" works now.** VoxVulgi does the walking itself. Agents only do the thinking: finding new sources, deciding which event a picture belongs to. An event turns green only when VoxVulgi itself saw the end of every source it knows for that event, and the label says how many: "Dug, 3 sources". It does not mean the internet is empty. An agent saying "done" or "nothing there" changes nothing. A blocked site shows as Waiting, never as "nothing found".

**What it will not do yet.**

- **It does not dig X, Instagram, TikTok, YouTube or Weibo.** Version one fetches only from public sites, without signing in. Fan accounts on X were the heart of the old jobs, so any event with known fan accounts stays amber ("Partly") in version one. That is the honest picture, not a fault.
- No frames from videos. No search engines.
- The existing Media Library page stays as it is. The new gallery lives on the new page; the old page switches right after version one.
- Sending pictures to Facial is a folder plus "Open in Facial", not automatic.
- From the old jobs, only job 0007's accepted pictures move in. Its video frames and jobs 0004 to 0006 come later. About 2.2 million leftover files, mostly raw video frames, are never touched.

**What it costs you.**

- New and adopted pictures get meaningless file names. You will not be able to open the folder in Explorer and find Karina. If VoxVulgi is broken, the pictures are unnamed files until the safety copy is rebuilt. That rebuild is tested before the first file gets such a name.
- It is slow on purpose: about one page every two seconds. One gallery site for one subject takes under an hour; a whole press archive takes about a week in the background.
- VoxVulgi must be open (minimised is fine) for agents to work.
- Every old "exhausted" claim is dropped. Everything starts as Not started.

**The risk, plainly.** Sites see your home address. A site that decides the traffic is automated can show challenge pages to, or block, everyone in the house for hours or days, including normal browsing and the existing YouTube, Instagram and TikTok archiving. This happened on five sites in the old job. VoxVulgi stops at the first sign and tells you. Later, if you allow reading X or Instagram through your own account, that account can be locked or closed for good; going slowly lowers the chance and does not remove it. Version one does not do this at all.

Fifteen questions are near the end. "All defaults" is a valid answer.

</topic>

<topic id="glossary" summary="The one glossary: screen words and internal words">

# Glossary

**On screen:** Subject, Event, Source, Picture, Tag, Note, Favourite, Hidden, New, Dug (Not started / Partly / Dug), Waiting (always with a sentence). "Book" comes with the name.

**Internal (plan, manual, code):**

- **walk**: VoxVulgi lists one source from newest to its end and fetches what it lists (`sb_walk`).
- **slice**: one bounded piece of a walk, 200 pages or 10 minutes, run as one existing image job.
- **task**: one judgement question for an agent, with a claim that expires (`sb_task`).
- **link to check**: a URL that might yield pictures (`sb_link`).
- **cell**: one event at one source; "kind of source" views are roll-ups.
- **kind of source**: official, partner, press, fansite, fan account, community, aggregator, operator.
- **claim / measured**: what an agent or old ledger says / what VoxVulgi itself saw.
- **journal**: the append-only recovery file.
- **seat**: one agent's narrow key.

</topic>

<topic id="method" summary="Part 2: the method and how depth is enforced, with the arithmetic">

# Part 2. The plan

## Method and depth

Version one has four steps: add subject, calendar (both operator, Milestone 1), walk (VoxVulgi, Milestone 2), find more (agents and operator, Milestone 2).

**A walk can end five ways, all measured by VoxVulgi:** true end (the site's own "no next page" and the control page still answers); reached known (met the newest item of the last clean walk); capped (site shows only its newest N, or the day budget ran out); blocked; empty and unconfirmed (zero items on a first walk). Only the first two count.

**Blocked is told apart from empty** by: a control page fetched before the walk and whenever a listing ends or returns nothing; a marker every listing page must carry; status 401, 403, 429, 503; redirect to another host or a sign-in path; challenge words; a body shorter than declared; a listing that stops exactly at a known cap; more than 20% missing files in 50 picture requests.

**Colour of an event for one kind of source:** Not started (no source listed or none walked); Partly (some sources walked past the event's date, or a walk was capped, or links remain unfetched); Dug (every listed source of that kind has a counting walk past the event's date and no links remain); Waiting (a source is blocked or needs the operator). The event's one colour is its weakest kind. Sources version one cannot walk (fan accounts, boards) keep the event at Partly with a sentence.

**Claims never close anything (L3).** An agent or old ledger may add a source, alias, link or event: applied at once, cells drop to Partly. Removing or deactivating a source, changing its kind or dropping an alias is a proposal that needs the operator's tick. A dismissed link stays until VoxVulgi fetched it or the operator clears it. "Nothing there" is shown beside the evidence and changes nothing.

**"How thorough"** replaces both dials: Quick (weekly walk, new items only), Normal (each source once to its true end, then weekly), Everything (Normal plus a monthly full re-walk). **Dig deeper** on an event re-walks its sources now and creates one find-sources task. No review-pile threshold: VoxVulgi does not sort. Pauses come only from measured conditions and show as Waiting.

**Arithmetic (L4).** Time = pages × 2 s + pictures × 1 s. Daily caps per host: 2,000 pages, 5,000 pictures. Counts marked * are assumptions.

| Work | Requests | Time |
|---|---|---|
| Gallery site, one subject: 120 galleries, 20 pictures each* | 120 + 2,400 | about 45 min |
| Press, one event, one outlet: 30 articles*, 3 pictures each* | 30 + 90 | under 3 min |
| Press, whole back catalogue of one outlet, 456 events | 13,680 pages | about 7 days at the page cap |
| Wiki file list, 5,000 files* | 10 + 5,000 | about 85 min |

A walk colours a whole column of events at once, under one request per cell. A normal cell closes in minutes to an hour; one subject across three sources takes about a week in the background, limited by the daily cap, not by agents.

</topic>

<topic id="agents" summary="Part 2: what agents use">

## What agents use

Five commands, none reaching the network or taking a file path: `sourcebook.status`, `sourcebook.lookup`, `sourcebook.task.next`, `sourcebook.task.answer`, `sourcebook.suggest`. Existing reads (`operation.get`, health, state, capabilities, manual) are reused.

Four task kinds, created by VoxVulgi from measured state: `find_sources`, `place` (pictures or old labels with no event), `check_source` (eight sample pictures: right person, mixed, wrong), `read_page`.

What VoxVulgi does with an answer: a source is test-walked by VoxVulgi and added (more work is safe); a link is queued for the crawler; a placement is applied marked "agent's opinion" for bulk confirmation; "mixed" or "wrong" raises checking at once; anything that lowers work waits for the operator; a remark closes nothing.

Agents do not close cells, write subjects, events or sources, navigate, take snapshots, adopt folders or start hand-offs. VoxVulgi makes no contact sheets; Facial and CUI Studio each have a renderer. Eight errors, each with the next move. A small client (`vv`) reads the seat, reuses the operation id on retry and forces UTF-8.

**Manual chapter (R14).** A fragment file merged beside the existing manual. Milestone 1 packets add one plain topic per screen. Milestone 2 adds four agent topics (what it is and the words; quick start; what you may suggest; errors and the never-list), five command entries and a 12-line quick start. A test asserts registered commands equal manual entries. It replaces the 255 KB rule spec.

</topic>

<topic id="packets" summary="Part 2: delivery packets in order with visible result, proof, needs, gate, rollback">

## Delivery

Standard proof for every packet: isolated headless profile; capabilities → command with operation id → independent row read → audit, snapshot, dump; governed core build at the assigned version. Every packet carries its manual text.

| # | Packet | You see | Proof beyond standard | Needs | Rollback |
|---|---|---|---|---|---|
| 0 WP-0356 | Decisions; spec section for the new page; mock-ups; spikes: picture-grid snapshot, one empty crate consumed by the engine, write wait and counts on a profile copy | Illustrated plan | Spike evidence | G0 | Nothing shipped |
| 1 WP-0357 | Gallery on library pictures: grid, viewer, slideshow, favourite on today's storage. No crate, no table | A real gallery | Fixture pictures in the profile; big page untouched | 0 | Revert page |
| 2 WP-0358 | Tags and notes under the picture; journal starts; three crates, store port, command registry, schema step | Tag and note on a picture and a video | Fake-store crate tests; Safe Mode write; second start; journal line per commit; lockfile diff | 1 | Revert touch points; tables stay inert |
| 3 WP-0359 | Subjects, hide, add library pictures and videos to a book; fourth crate | Karina's book | Age-at-date filter test | 2 | Drop prefixed tables |
| 4 WP-0360 | Calendar: events, quick add, list and year strip, eras, vault read, old event list as candidates, add to event | Timeline with pictures; add a future appearance | Vault files byte-identical; re-import adds nothing | 3 | Delete import batch |
| | **Milestone 1, gate G1** | | | | |
| 5 WP-0361 | Recovery: standalone rebuild from the journal alone; "Make a readable copy" | A readable folder on request | Drill: remove the database, rebuild, compare counts and hashes | 2 | Additive |
| 6 WP-0362 | Adopt job 0007 stills from ledgers, by hard link | Old pictures by event; "No event yet" shelf; mismatch report | Dry run; only ledger-named files read; zero writes under the job root | 4, 5, G3 | Delete batch and links |
| 7 WP-0363 | Dig loop on the existing crawler: three public sources, slices, colours from measured walks, pacing, address guard, six crawler fixes, seats and bridge fixes, five commands, client | Press Dig; pictures arrive | Fixture: 429, challenge page, private-address redirect refused; blocked never shown as empty; operator image job runs between slices; one bounded live canary | 4, 6, G2 | Crawler options default to today's behaviour |
| 8 WP-0364 | "While you were away", Waiting sentences, pause, Dig deeper, "I found one you missed", How thorough | The landing screen | Zero navigate calls by a seat | 7 | Revert screen |
| | **Milestone 2 = version one, gate G4** | | | | |

**Gates.** G0: name; store, tile and journal locations; spikes passed; start beside the open packets. G1: the operator has used Milestone 1. G2, before any network packet: WP-0351 closed or shown not to touch the crawl path; risk statement given. G3, before any hash-named file: packet 5 drill passed. G4: which later item comes next.

**Beside WP-0351 to WP-0355.** Milestone 1 touches none of the engine's hot files; each touch point is its own small commit. Milestone 2 edits only the crawler file. A proof runs only on a commit where the open packets' focused tests pass. Packet 7 is the largest; it can split into "fixture loop" and "agent seats and tasks".

</topic>

<topic id="risks" summary="Part 2: risk register">

## Risks

| Risk | Control |
|---|---|
| Version one cannot reach the best sources | Said in Part 1; signed-in walks only after an explicit yes per platform and account |
| Home connection or a site blocks | One request at a time, control page, stop on first signal, hold 1 h doubling to 24 h, no automatic speed-up |
| An agent games "Dug" | Only measured walks count; lowering work needs the operator's tick |
| Database lost while files have hash names | Journal on another disk, standalone rebuild, drill as gate G3 |
| Sourcebook saves wait behind, or delay, existing writes | Chunks of 200 rows with pauses; spike measures wait; "saving…" until committed |
| A long crawl blocks the operator's own image jobs | Slices; the next slice is queued only after the last ends |
| Agents move the operator's screen or reach destructive commands | Seats limited to five commands; navigate, snapshot and dump need the full token |
| C: nearly full (2.3% free) | Nothing bulky on C:; absolute free-space guards |
| Fetch to private addresses; scraped text as instructions | Address guard on every hop; links from pages untrusted; scraped text shown as plain text only |
| A hard-linked file edited in place | Size and time check when served or handed off; mismatch quarantined |
| Calendar thin, most adopted pictures without event | Old event list as candidates; shelf plus `place` tasks; said up front |

</topic>

<topic id="migration" summary="Part 2: migration of jobs 0004 to 0007 including frames">

## Migration (R21)

What job 0007's 2,422,993 files are: 5,305 stills named by ledgers (0.2%); at least 933,000 video frames (174,084 accepted from 503 videos, at least 757,654 raw); the remaining 1.48 million are probably raw frames too (inferred, not counted).

**Job 0007 stills, packet 6.** Operator-started. Dry run: stream three ledgers, replay to one final state per picture, list two named folders one level deep (accepted, operator rejects), report rows, present, missing, repeats. Then per file: hash through the old path, journal line, hard link into the store under its hash name, compare size and time. Extension from content. Old facts (source link, account, event date) are carried as claims. Operator rejects become Hidden. Pictures attach by event id (92 rows), then exact date; the rest wait under "No event yet". The 21 fan accounts are imported and shown as not possible yet. Nothing starts Dug. The job is frozen; VoxVulgi writes nothing inside it. If store and job are not on one NTFS volume, stills are copied.

**After version one, in this order.**

1. Job 0007's 174,084 accepted frames: frame number ÷ 4 gives the second in the video. They add about 1.2 million rows; that number, and whether frames are pictures in the gallery, is the decision gate. The old job deleted its videos, so frames cannot be re-made.
2. Jobs 0004 to 0006: accepted pictures by the same ledger procedure, then digging restarts under walks. Their ledger shapes are not inspected (round 3).
3. Raw frames and scratch, about 2.2 million files: never registered. VoxVulgi never deletes them. Once accepted files are hard-linked, the operator can remove an old tree and adopted pictures survive.

Old jobs are not continued in their folders, and no rule from the old initializer survives; the 705-row source log is attached as notes, not as coverage.

</topic>

<topic id="appendix-a-ui" summary="Appendix A: UI and front end">

# Appendix A. UI (detail: `round_2/ui_frontend.md`)

- Milestone 1 is three tabs: Pictures, Calendar, Subjects. No side rail, inspector, compare or month grid. The page does not scroll; the grid is the only scroller (snapshots would otherwise be blank).
- Every key has a visible button; undo on every change; delete is not offered.
- Page rules: no agent event changes tab, scroll, selection or focus; new results show as a "75 new" pill; "Saved" only after the store confirms.
- V13: 19 tests read the big page as text; 7 pin the Media Library or its shared query, 12 pin archiver tabs. None moves in version one. "Text absent" tests silently pass when code moves, so the later split must re-aim them.
- R9: tags apply to any library item, so videos, Instagram and TikTok items are taggable from the new page in packet 2; tag fields inside the old archiver pages arrive with the Media Library switch.
- The list-first spec line stays in version one; one spec section and one build-rule line are added.

</topic>

<topic id="appendix-b-workflow" summary="Appendix B: workflow">

# Appendix B. Workflow (detail: `round_2/workflow.md`)

- V3: the timeline skill is the vault's only writer, append-only; VoxVulgi reads and never writes. The skill's eleven statuses show as five words: Coming up, Moved, Cancelled, Happened, Unclear. A passed date does not prove an event happened.
- "While you were away" content: three sentences; up to five Waiting lines with one button each; new pictures per event; next seven days; a trust line (pictures you found that VoxVulgi missed; tasks done and expired; pictures without a VoxVulgi fetch record).
- Hand-off: one neutral manifest keyed by sha256 serves the readable copy, Facial and CUI Studio's sorter; one long-lived folder per subject; decisions are read back by sha256. Version one makes the folder only.

</topic>

<topic id="appendix-c-data" summary="Appendix C: data model">

# Appendix C. Data model (detail: `round_2/data_model.md`)

- V1: a library item has no content hash, size, page link or picture date, and exactly one provenance and one lineage row.
- T1: a sourced picture is an existing library item with side records.
- Tables: **11 new**, prefix `sb_`. Milestone 1: `sb_note`, `sb_subject`, `sb_item`, `sb_event`. Milestone 2: `sb_source`, `sb_publication`, `sb_link`, `sb_walk`, `sb_capture`, `sb_cell`, `sb_task`. Schemaless with typed fields, caller-made ids, upserts only.
- Tags (R9): the **four existing tag tables are reused**: `tag` and its link table for operator tags, `smart_tag` and its link table for agent and import suggestions, with added fields (kind, aliases, actor, time, state). Search already reads them.
- V6: startup checks the 74-table list only when a profile is created, so added tables are tolerated.
- V3: the vault holds 5 event records and 2 planned events for IVE, Itzy and Odd Youth.
- Dates use the vault's time shape plus two bounds; age at capture is computed at query time.
- The eight kinds of source cover job 0007's 705 source rows.

</topic>

<topic id="appendix-d-acquisition" summary="Appendix D: acquisition">

# Appendix D. Acquisition (detail: `round_2/acquisition.md`)

- V4: YouTube, Instagram and TikTok pace inside child tools, so one host gate cannot pace them per request. Version one leaves those lanes alone and Sourcebook refuses their hosts.
- First three sources, by the tool census: kpopping (26 old scripts), Korean press article pages (Xportsnews first), Fandom wiki file list through its official API. Three shipped profiles as data; no learned or proposed profiles.
- Six verified crawler defects fixed in packet 7: no pause between pictures; a 403 or 429 page skips the pause; redirects followed; the cookie sent to every host; no private-address check; pictures checked by first bytes only.
- Sourcing runs send no cookie. Known URLs from the old ledgers (8,623 rows) cost no picture request.
- V11: `hsscrap` (capture and hand-off model), `rss` (end-state words), `handshake_canonical_json` (manifest and journal hashing), `Ferric_Forager` (only its address table fits). The assets pin dependency versions that differ from the engine's.
- Every parked item has a named spike in the role file.

</topic>

<topic id="appendix-e-runtime" summary="Appendix E: runtime reliability">

# Appendix E. Runtime (detail: `round_2/runtime_reliability.md`)

- Version one adds no thread, no lane, no timer.
- V5: writes are sent once; errors are strings; a timed-out write has an unknown outcome. One new engine file exposes read and chunked write and maps the two exact strings to typed errors.
- V9: the pinned HTTP client keeps 3 idle connections per host with no cap on active ones. Sourcebook makes at most 2 store reads at once.
- V14: C: 174 GB free (2.3%); D: 3,619 GB free; database 3.83 GB on C:; thumbnail cache full at 512 MiB; no staging exists today.
- Crash steps: download into staging while hashing → journal line → rename to the hash name → database write. Start-up lists only the staging folder.
- Start values: write chunk 200 rows; pages of 200 rows, 3 queries per view; pause below 20 GB free on the database volume and 25 GB on the library volume; task claim 30 minutes; bridge 16 connections, 2 requests a second per seat, 128 KiB body on every route.

</topic>

<topic id="appendix-f-agents" summary="Appendix F: agent tooling and bridge">

# Appendix F. Agent tooling (detail: `round_2/agent_tooling.md`)

- V8: one token reaches every command, including subscription deletes and history purge; it sits in plain text in a file. Actor names are self-declared. `navigate`, `snapshot` and `dump` need no token on the normal profile, and `navigate` switches and scrolls the operator's page. No start-minimised mode exists; the operator can minimise by hand.
- **Fixes and packets.** Packet 2: a bookkeeping command class that works in Safe Mode. Packet 7, before any seat is issued: seat keys limited to the five commands with the actor taken from the seat; `navigate`, `snapshot` and `dump` require the full token on the normal profile; Origin and Host check; body cap, connection cap and per-seat rate limit on every route; no path parameter in any agent command.
- Honest limit: the full token file stays readable by the same Windows user. Seats stop mistakes and injected instructions, not a program that goes looking.
- V12: CUI Studio's sorter opens a folder and returns confirmed decisions by sha256; VoxVulgi does not start it in version one.

</topic>

<topic id="appendix-g-architecture" summary="Appendix G: architecture and crates">

# Appendix G. Architecture (detail: `round_2/architecture_delivery.md`)

**Crates (R18): four at Milestone 1, seven at version one.**

| Packet | Crate | Owns |
|---|---|---|
| 2 | `voxvulgi_kernel` | store port, typed errors, ids, dates, command descriptor, journal line format |
| 2 | `voxvulgi_annotations` | tags and notes |
| 2 | `voxvulgi_sourcebook_host` | the only crate naming the engine |
| 3 | `voxvulgi_sourcebook` | every Sourcebook record and write |
| 5 | `voxvulgi_journal` | journal reader, readable-copy planner |
| 5 | `vv` | standalone rebuild; agent client from packet 7 |
| 7 | `voxvulgi_gates` | host pacing, address guard, block classification |

- How this honours "no more large crates": no feature code enters the 124,000-line engine (one small port file); a crate boundary is a transaction boundary; a crate splits at about 5,000 lines; a manifest test stops any crate but the host from naming the engine. Breaking up the existing engine is not in version one.
- V7: the dig loop enqueues through an existing public function; no lane or job-type edit. The image track runs one job at a time.
- Both lockfiles gain local packages; proof compares resolved versions.

</topic>

<topic id="decisions" summary="Decisions log with losing options">

# Decisions

| # | Decision | Why | Loser |
|---|---|---|---|
| 1 | Sourcebook writes take the existing write lock, inside the engine's port file | V5: the lock is app-wide (about 160 sites, 38 files); tags now live in existing tables; existing writes are sent once, so an unserialised writer could make them fail. Consequence: a save can wait about a minute behind a root rebind; chunks stay small | No lock for prefixed tables (architecture); reopen if the spike shows routine waits |
| 2 | The engine keeps its one capture transaction; Sourcebook writes side rows afterwards from the job's lineage, repeatably | L10; no edit to a hot engine file | Sourcebook statements inside the engine transaction (data model, runtime) |
| 3 | Tiles: existing 480 px generator, own cache on the data disk, 5 GB cap, 2 workers on view, 1 ahead at 5 a second, 8 requests in flight | The existing cache is full and on C: | Keep the 512 MiB cache (UI); new 320 px tiles (runtime) |
| 4 | Database stays in app data on C:; picture store, staging and tile cache on the data disk; journal on the data disk outside the store, second copy in app data. All are settings | C: is 2.3% free; a journal beside the database dies with it | Journal first in app data (data model) |
| 5 | 11 new tables, 4 reused tag tables, 4 then 7 crates, 5 agent commands; tables named after the internal words | One set of numbers | `sb_probe`, `sb_order`, `sb_lead`; 9 commands; 14 tables |
| 6 | "Dug" is per kind with its source count; the event colour is the weakest kind, with no exemption for sources version one cannot walk | Honest about X | Colour over walkable kinds only |
| 7 | The old 456-event list enters the calendar in Milestone 1 as unconfirmed candidates | The vault holds 7 events (IVE, Itzy, Odd Youth) | Import only at adoption |
| 8 | No search route in version one; "How thorough" has no search steps | Three roles; highest home-address risk | 40 queries a week (workflow) |
| 9 | Picture pace 1 a second, 5,000 a day per host | The slower figure | 2 a second, 20,000 a day (runtime) |
| 10 | Favourites stay on today's storage until the Media Library switches | One truth; big page untouched | Copy into the store at packet 2 |
| 11 | Recovery packet before adoption; adoption by hard link | L7; hash names from day one | Adopt in place first (architecture) |
| 12 | Task claim 30 minutes | Long gaps between calls | 15 minutes |
| 13 | Sourced picture = library item with side records; tag tables reused; vault read-only; receipts stay files; no new lane or writer thread | Verified schema; L6; L9 | Round 1 D4, D14, D15, D16, D20 |
| 14 | Sourcebook refuses provider hosts; provider lanes untouched | V4 | One gate over all lanes |

</topic>

<topic id="not-in-version-one" summary="What is left out, in the order it would come next">

# Not in version one (in the order it would come)

1. The main Media Library on the new gallery; splitting the big page; tag fields in the archiver pages. Needs WP-0354 closed.
2. Signed-in walks of fan accounts (X first). Needs an explicit yes and a named account, WP-0355 closed, cookie rules, a shared admission gate with the provider lanes; gallery-dl only if its spike passes.
3. Hand-off runs to Facial and CUI Studio with decisions read back; the small Facial change.
4. Job 0007's accepted frames; jobs 0004 to 0006.
5. Frame lane from library videos.
6. Search adapter, community-board adapter, archive lookups.
7. Calendar: month grid, notifications, phone feed, web seeding; whether VoxVulgi ever writes the vault.
8. "Looks like this", compare, saved views, tag parents, tags on events and sources.
9. Second-agent checks and yield models, only if version one shows false "Dug".
10. Writer queue, receipts table, hash chain, fencing, separate database; engine extraction and workspace unification.

</topic>

<topic id="operator-questions" summary="Fifteen questions, each with a default and what changes">

# Questions for you

| # | Question | Default | What changes |
|---|---|---|---|
| 1 | Which name: Sourcebook, Chronicle, Sourcing Desk? | Sourcebook | The label everywhere; costly to change later |
| 2 | Why meaningless file names: so nobody browsing the disk can tell, or just neutral and tidy? | Neutral and tidy | If privacy: the safety copy is kept elsewhere and readable copies are discouraged |
| 3 | Which disk holds the picture store? | The data disk with the old jobs | There, adoption copies nothing |
| 4 | May the small safety notebook (which picture is whose) live on the data disk, outside the picture folders? | Yes | Where recovery starts from |
| 5 | Reading X through your account can get it locked or closed for good. Should VoxVulgi ever do it, and with which account? | No, until you say yes and name one | Without it, fan accounts stay undug |
| 6 | If a site blocks your home connection for a day, is that an acceptable price? | Yes; VoxVulgi stops at the first sign | If no: fewer sites, slower |
| 7 | May agents work while VoxVulgi is open but minimised? You start it. | Yes | Unattended work |
| 8 | For an old job, may VoxVulgi read its ledgers and list only two folders (accepted, your rejects)? | Yes | Without it, no old pictures in the book |
| 9 | May the old job's 456 events fill the calendar as "unconfirmed", confirmed in bulk? | Yes | Otherwise the calendar starts almost empty |
| 10 | Events from your Obsidian notes are edited in the notes, not in VoxVulgi. Acceptable for now? | Yes | Otherwise a later packet must write the vault |
| 11 | At group events, keep pictures of other members too? | Only subjects you added | Disk use and sorting load |
| 12 | Who comes after the first subject, and how many in the first months? | Her group | Subject list design |
| 13 | How do you hear about upcoming appearances (X, Weverse, fan calendars, screenshots)? | X and official notices | Which add path comes first |
| 14 | A Windows notification when VoxVulgi waits for you or an event is tomorrow? | In-app line only for now | Whether it enters version one |
| 15 | Start beside the VoxVulgi work still open, or after it? | Beside it | Start date |

Told, not asked: Normal thoroughness; dark viewer; heart only; agents' opinions shown marked; VoxVulgi pauses itself when a disk runs low; an agent's opinion is never final.

</topic>

<topic id="unverified" summary="Claims carried without verification">

# Unverified claims

- Every pacing number, daily cap, time estimate and count marked *: start values until a fixture run and one live canary.
- Tile speed; snapshot fidelity for picture grids; whether the tile generator can write to a second folder or holds a store permit while ffmpeg runs.
- Write-lock wait under a busy queue; counts at 3 million rows; server-side retry on the pinned database.
- Startup tolerance for added tables and store-only commands while minimised (read in code, not run); workspace inheritance.
- What 1.48 million of job 0007's files are; ledger shapes of jobs 0004 to 0006.
- Whether a "same post" query exists; how library roots apply to pictures; whether local import copies or registers in place.
- Whether the crawler resumes from a cursor, accepts provider hosts today, or restarts a job left running after a crash; queue priority between operator and Sourcebook jobs.
- Pacing inside the Instagram tool; maturity and freshness of the shared assets.
- kpopping answered 403 to one automated fetch on 2026-12-03.

</topic>

<topic id="coverage" summary="Requirement coverage R1 to R22">

# Requirement coverage

| Req | Version one | Gap |
|---|---|---|
| R1 manager and bookkeeper | Walks, colours, tasks (packets 7, 8) | Three public sources only |
| R2 sorting stays outside | No sorter; neutral manifest designed | Hand-off runs are later |
| R3 source tracking | Sources, walks, cells (7) | — |
| R4 calendar first | Calendar in Milestone 1 (4) | Seed mostly unconfirmed |
| R5 depth | Only measured walks count | Fan accounts undug |
| R6 frames; existing modules | Archiver pictures and videos attachable by hand (3, 4) | Frames later; standing link and video counts undesigned |
| R7 opaque names | Hash names from adoption on (6, 7) | Videos and earlier library pictures keep their names |
| R8 future appearances | Quick add, "Tomorrow" line (4) | Notifications later |
| R9 tags | Existing tables, any library item (2) | Old archiver pages later |
| R10 notes | Under the picture (2) | Search within the view only |
| R11 challenge | Critiques answered | — |
| R12 primitives | Three profiles replace about 45 scripts; five agent commands | Other sites later |
| R13 headless, visible | Bridge only; landing screen (8) | App must be open |
| R14 manual | Chapter per packet | Screen topics not outlined |
| R15 name | Working name | Question 1 |
| R16 runtime concerns | Pacing, guards, journal, measured evidence, seats, claims | Numbers unmeasured |
| R17 gallery | New gallery first (1) | Old page switches after |
| R18 small crates | 4 then 7 | Engine not yet split |
| R19 GPU | None used | — |
| R20 questions | 15 | — |
| R21 migration | 0007 stills (6) | Frames and 0004 to 0006 later |
| R22 tool evidence | Census chose the three sources | — |

</topic>

<topic id="round-3" summary="Unresolved disagreements and load-bearing unverified claims, each assigned">

# For round 3

**Unresolved or provisional.**

1. Capture write (decision 2): is lineage indexed by job; second capture of the same bytes; where the journal line and hash name hook into the crawler. Data model + architecture + runtime.
2. Write lock (decision 1): confirm with the packet 0 spike; name the wait that reopens it. Runtime + architecture.
3. Event colour when listed sources cannot be walked (decision 6). Workflow + UI.
4. **R6 is half designed.** By hand it works in packets 3 and 4 with no fetch: one side row per item. No role designed a standing link "this subscription belongs to this subject", automatic placement by upload date, or videos in the Pictures tab and calendar counts. Data model + UI + acquisition.
5. Adoption write path: which engine function makes a library item for an adopted file; library roots; a Facial workspace over hash-named links. Data model + architecture.
6. Ledger shapes of jobs 0004 to 0006; the frame decision. Workflow + data model.
7. Tile cache folder, tile rate, store permit during ffmpeg. UI + runtime.
8. Album storage (no table; a tag kind is the candidate); a home in the 11 tables for every agent answer row. Data model + agent tooling + UI.
9. Bridge: close the token-less `navigate`, `snapshot` and `dump` now as their own small packet? Effect on documented agent flows; where seat files live. Agent tooling + runtime + architecture.
10. Manual topics for the Milestone 1 screens. UI + agent tooling.
11. Shared assets: address table exposed by its owning asset; version-pin clash; a discovery run with fetch. Architecture + acquisition.
12. Packet 7 size and split. Architecture.
13. The old event list in Milestone 1 bends "no migration" (L1); fallback is quick add only. Lead.

**Load-bearing and unverified.**

14. Packet 0 spikes: picture-grid snapshot, counts at 3 million rows, lock wait, second start with added tables, workspace inheritance. UI, runtime, architecture.
15. Crawler: resume from a cursor, restart after a crash, queue priority, provider hosts accepted today. Acquisition + runtime.
16. What the other 1.48 million files of job 0007 are. Workflow.
17. Store and job on one NTFS volume; hard links under tools that edit in place. Data model.
18. All pacing numbers, against one fixture run and one live canary. Acquisition + runtime.

</topic>
