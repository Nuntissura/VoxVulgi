---
file_id: sourcing-manager-planning-20261203-round-1-synthesis
file_kind: plan_draft
updated_at: 2026-12-03
round: 1
status: draft_v1
authority: none (planning input; code and governance files are canonical)
inputs: ui_frontend, workflow, data_model, acquisition, runtime_reliability, agent_tooling, architecture_delivery
---

<topic id="one-page-summary" summary="Plain-language summary for the operator">

# 1. Summary

**What you get.** One new page in VoxVulgi, working name **Sourcebook**. Each subject (an idol, a performer, a fashion house, a studio) has one book with four things in it:

```text
 SUBJECT ──> CALENDAR ──────> COVERAGE ───────> PICTURES ──────> FACIAL
 who         every event,     per event: which  gallery, tags,   sorting stays
             past + announced places were dug   notes, origin    where it is
```

**What changes for agents.** They stop writing scripts and stop typing "done". VoxVulgi hands out one piece of work at a time, runs the fetching itself, and writes down what really happened. A place counts as dug only when VoxVulgi's own records show it (lists walked to the end, required searches run, almost nothing new in the last three tries). This is the fix for "surface look-ups only".

**What you see.** A calendar coloured by how deeply each event was dug. A picture gallery with a large viewer. An inbox ("75 new for MMA red carpet"). A plain status line ("Calm", "Blocked: site X until 14:20"). One pause button.

**File names.** New pictures get meaningless names in meaningless folders. Only VoxVulgi knows what belongs to whom, and it keeps a nightly backup of that knowledge.

**Old jobs.** Nothing is deleted or moved. VoxVulgi registers the old files where they are; every old "exhausted" claim starts again as "partly dug".

**Order of delivery.** First you see your old job 0007 inside the new book (calendar, pictures, honest coverage). New downloading comes second, slowly on purpose so sites do not block you. Hand-off to Facial, second-opinion checks and the Media Library revamp come third.

**No GPU is used anywhere.** About 50 GB free on the fast local disk is needed as a waiting area for downloads.

25 questions for you are in section 17, each with a default.

</topic>

<topic id="name-and-vocabulary" summary="Ranked name shortlist, fit test, one vocabulary">

# 2. Name and vocabulary

| Rank | Name | Why | Idol | Adult performer | Fashion house | Design studio |
|---|---|---|---|---|---|---|
| 1 | **Sourcebook** | A book of sources per subject; matches "bookkeeper" (R1) and "track sources" (R3); "sourcebook" is already a design and fashion word | fits | fits | fits | fits |
| 2 | Chronicle | Says calendar-first | fits | fits | fits | fits, but hides sources and gallery, and gives two words for the timeline |
| 3 | Sourcing Desk | Plain like VV's other page names | fits | fits | fits | fits, but names a place, with no per-subject noun |

Not shortlisted: Scout (names only the finding step; "talent scout" reads wrongly for performers), Dossier (reads as an investigation file on a person), Trove (names the result, not the method), Almanac, Fieldbook, Tracebook, Fieldwork, Collection Planner.

Follows from the name: command family `sourcebook.*` (client `vv sourcebook …`, alias `vv sb`), table prefix `sb_`, crates `voxvulgi_sourcebook_commands` and `voxvulgi_sourcebook_host`, page id `sourcebook`. Tag and note commands are app-wide (`annotations.*`) because R9 extends them to the archivers. The name must be final before WP-0357; the table prefix cannot change cheaply afterwards.

**One vocabulary (used in the rest of this plan, the manual, the UI and the code).**

| Word | Meaning | Replaces |
|---|---|---|
| Subject | Person, group, brand, studio, organisation | profile, artist |
| Event | One dated or undated happening; a future one is an event with schedule `announced` | appearance, occasion |
| Source family | Who published: `official`, `partner`, `press`, `fansite`, `fan_account`, `community`, `aggregator`, `operator`; `unknown` must be resolved | 579 free strings; three differing lists |
| Platform / route / capture kind | Where (x, naver_blog…) / how reached (account_enumeration, gallery_listing, page_extract, search, feed_or_api, archive_recovery, operator_upload) / what (original_still, video_frame, video_cover, derivative) | mixed strings |
| Source | One account, site, channel, board or feed | outlet |
| Publication | One post, gallery, article, video, thread | container (clashes with "video container") |
| Lead | Something found that might yield media | tip, seed |
| Probe | One recorded walk or search with counts | sweep (data model) |
| Capture | One recorded fetch of one media URL | grab |
| Item | One unique file, id = sha256 | asset |
| Cell | Event × source family (stored per source underneath) | branch |
| Work order | One leased piece of work VV deals out | unit, assignment |
| Hold | A stop with a plain reason and next-attempt time | — |
| Suggestion | An agent's keep/drop opinion; never final | verdict |
| Receipt | VV's record of one command | — |
| Site profile / recipe | Site knowledge / query template, as data | site_rule, query shape |

</topic>

<topic id="method-and-depth" summary="Lifecycle stages, cell states, how depth is enforced">

# 3. The method

```text
OPERATOR          VV (manager and bookkeeper)                AGENTS          FACIAL
new subject --> 1 SET UP   names, aliases, birth date, starter roster
                2 MAP      skeleton timeline from schedules  <-- confirm
                           and imports (to a floor, not 100%)
                3 SWEEP    walk each dedicated source end    <-- run VV tools
                           to end; items land by post date;
                           unknown events appear by themselves
                4 DIG      deal work orders, thin cells      <-- run the probes
                           first; cells close on evidence        VV names
                5 CHECK    blind second pass                 <-- second agent
"I found this" ->          any miss reopens the cell
                6 HAND OFF batch + list keyed by sha256 ----------------> identity, dedupe,
look, steer <-- 7 LEARN    decisions return by sha256   <---------------- keep/review/cull
                8 WATCH    weekly plan check; dig windows day 1 / 7 / 30 / 180
```

Sweep is the main change to the operator's idea: walking one dedicated account once fills a whole column and discovers events (277 of 456 events in job 0007 came from enumeration). Event-by-event digging is spent only on thin cells. Work-order kinds: `map`, `sweep`, `dig`, `check`, `review`.

**Cell state (one vocabulary, all computed by VV):**

| State | Meaning | Glyph |
|---|---|---|
| `untouched` | No probe yet | `.` |
| `working` | A work order holds it | `~` |
| `partial` | Worked, rule not met | `:` |
| `dug` | The rule below is met | `#` |
| `blocked` | Stopped by the site; shows what unblocks it and when VV retries | `x` |
| `not_applicable` | Operator or subject-type rule only | `-` |

Plus a **stop reason** (`enumerated_all`, `saturated`, `nothing_found`, `wrong_or_noisy`, `http_block`, `login_required`, `rate_limited`, `source_gone`, `predates_source`, `budget_spent`, `operator_closed`), a **thin** flag (found far under expected), and **counts** derived from probes and captures. An agent's own claim is stored as "asserted" and shown beside the evidence ("agent says done: 1 page, 11 items").

**A cell becomes `dug` only when VV can see all six:** (1) every active source of that family walked past the end of the event window; (2) the required recipes for that family run by VV's own search tool; (3) one "who else posted this" discovery probe, whose finds join the roster and reopen other cells; (4) every lead followed or dismissed with a reason; (5) the last three probes each returned under 5% new items; (6) yield is not far under expected, otherwise the cell is thin and needs the blind check or an operator waiver. The requirement table is data per family.

**Blind check.** A second agent gets the same cell, other recipes, no view of the first pass. VV compares finds, not reports: 23 found, 28 found, 9 shared suggests about 72 exist, so the cell reopens. It is a flag, not a count. Rate: every thin cell, one in five others, adapting to each agent's miss record. **Operator-beatable test:** any URL you drop that VV did not have is logged as a miss and reopens the cell.

**Stopping the rule-patch pendulum.** Coverage never blocks import; it only blocks closing a cell. Two dials replace rule edits: **Depth** (saturation threshold, check rate) and **Flow** (when unreviewed stills pass a cap, VV deals review preparation instead of dig work). A failure becomes a check, a setting or a data rule; a new manual paragraph is the last resort and the chapter has a fixed size.

| Enforced by VV | Advice in the manual |
|---|---|
| Capture carries event, source, run | Which phrasing works on which site |
| State, counts, hand-off text | Borderline identity judgement |
| Next work order, lease, expiry | Order of probes inside one order |
| Closed family list, no free-text status | When to suggest a new family |
| Per-host pacing, budgets, block records | Site quirks (kept as profiles) |

**Learn.** Facial decisions return by sha256 and give kept-yield per cell and precision per source; a source with many wrong-identity results is switched to per-image identity checking. Expected yield comes from per-kind medians in VV's own data.

**Operator rhythm.** Daily, five minutes: the Today strip. Weekly, thirty minutes: look ahead on the calendar, glance at the grid, read the miss log, set priorities.

**Calendar rules.** Planned events use the status ladder of the operator's existing timeline skill (announced, confirmed, changed, postponed, cancelled, occurred), re-read weekly. Dig windows are created with the event (day 1: official, press, previews; day 7: fan accounts, fancams, Instagram; day 30: blogs, forums, galleries; day 180: re-uploads, archive drops); overdue windows on one event merge into one order. Recurring shows are a series; placeholders appear only inside an active promotion period. A tour is a parent with one event per date. Every event stores earliest and latest day plus precision; three separate facts are kept: date precision, confidence, disclosure. Unknown-date items sit on a side shelf, optionally "after A, before B". Events found first from photo clusters start `unverified` and create no dig work until labelled. Media with no event (selfies, adverts, scans, pre-debut) goes into month buckets so the grid has no holes.

</topic>

<topic id="what-the-operator-sees" summary="Page lanes, wireframes, tags, notes, inbox">

# 4. What the operator sees

One new page, lanes: **Inbox · Calendar · Subjects · Sources · Gallery · Activity**. A status strip sits on top of every lane. No cards; a picture tile is the picture itself.

```text
CALENDAR
+--------------------------------------------------------------------------+
| Subject: [Karina x] [+]   Type v   Coverage v   | Year  Month  List  Lanes|
| Quick add: [ karina 14 dec 19:00 MMA, Seoul____________________ ] Enter  |
+--------------------------------------------------------------------------+
| 2019 ..........................  pre-debut                                |
| 2024 .:#..#:.##..:.#..#:..#.#:.  # dug  : partial  . untouched  x blocked |
| 2026 .:#..#:.##..:.#..#:[today] o  o     o   o = announced, not happened  |
+--------------------------------------------------------------------------+
| Dec 2026               | 14 Dec  MMA red carpet   Seoul 19:00 KST         |
| Mo Tu We Th Fr Sa Su   | Coverage [##:.x.. ] 0 images                     |
| [14]15 16 17 18 19 20  |  fansite    untouched                            |
|  o MMA                 |  community  blocked: sign-in needed  [Open]      |
+--------------------------------------------------------------------------+
```

Four views, one date cursor: year heat strip (the "how complete are we" picture), month grid, list (agenda; the workhorse), lanes (one row per subject or member). Adding an event: quick-add line, click a day, or paste the announcement link and approve what the agent filled in. When an announced date passes, the event moves to "Happened, not dug yet" in the Inbox. Dates show in the event's local time.

```text
GALLERY
+--------------------------------------------------------------------------+
| [Scope: Karina > 2024 > MMA red carpet]  Search____  Size --o--  Fit|Fill |
| Sort v  Filters v  [New only]  Select  |  Grid  Viewer  Compare  Survey   |
+-------------+-----------------------------------------------+------------+
| SCOPE       | 2024-11  MMA red carpet            87 images  | INSPECTOR  |
|  Inbox (75) | [img][img][img][img][img][img]             |Y | Where from |
|  Subjects   | 2024-10  Airport GMP               41 images |E |  Subject > |
|  Events     | [img][img][img][img][img][img]             |A |  Event >   |
|  Sources    |                                             |R |  Source >  |
|  Tags       |                                             |S | Tags [+__] |
|  Saved views|                                             |  | Note ____  |
+-------------+-----------------------------------------------+------------+
| 2 selected of 87 | Tag  Add to event  Favourite  Send to Facial | Undo    |
+--------------------------------------------------------------------------+
Viewer:  [<]   large image, wheel = zoom, drag = pan   [>]   filmstrip 12 / 87
```

- Uniform tiles (whole picture visible, "fill" optional), size slider, date scrubber with event ticks. Modes: Grid `G`, Viewer `E`/Enter, Compare `C` (linked zoom), Survey `N`; Esc steps back; `P` jumps to origin.
- Selection: click, Shift-range, Ctrl-toggle, rubber band, "select all N matches" (stored as filter plus exceptions). Bulk: tag, favourite, link to event or subject, send to Facial. Delete keeps today's in-window question and is not agent-operable.
- Inspector "Where it came from": Subject → Event → Source → page link → run → capture date → age at capture. Every line re-scopes the gallery. Filters include date range and age at capture ("certainly in range" by default, "possibly in range" on request).
- Pictures: a tiny blurred placeholder stored on the row, a 320 px grid tile, a 1600 px viewer copy made on first open; all lazy, CPU only, capped cache. Tiles load through an app media address by item id, never by path.
- The gallery query is bucketed: counts per month or event first, rows per bucket on demand, on its own projection permit. A tile exposes exactly one agent action (the audit caps at 1,500 elements); the grid declares itself as a scroll region with total and rendered counts.
- One scroller, compact header, dark neutral surface in the viewer.
- Spec edits needed before any build (`PRODUCT_SPEC.md`): `:674` and `:202-203` Gallery and List become two equal layouts over one query (Gallery default for images, List for video and audio, saved per view); `:91` / `:187-188` tiered lazy thumbnails over the app media address; `:671` tags and notes keyed by item id like favourites; `build_rules.md` one line saying a picture tile is not a card.

```text
SUBJECT PAGE
| [portrait] KARINA (aespa)  aliases...  born YYYY-MM-DD      [Edit] [Note] |
| Events 456 | dug 212 | images 10,285 | blocked 3 | last run 2h ago        |
|  Timeline  |  Gallery  |  Sources  |  Notes                               |
| Source            Family     Status   Last check  Depth    Images  Yield  |
| @fansite_a        fansite    active   2h ago      all      832     high   |
| dcinside gallery  community  blocked  1d ago      p.40/??  120     low    |
|   hold: sign-in needed  [Open sign-in]                                    |
```

- **Coverage**: one small segmented bar per event (one segment per family, state by shape and colour, plus image count). Full matrix in Sources: rows = events, columns = families, with a "by platform" toggle; number = found against expected. Clicking a cell opens a drawer with the trail: recipes run, accounts walked, pages reached, new against known, checker result.
- **Inbox**: a Today strip (new per subject, holds that need you, thin cells, overdue windows), then new items grouped by event: "MMA red carpet: 12 → 87, +75 new, 140 duplicates skipped, 6 held", a 12-tile strip, **Review**, **Mark seen**. A "75 new, refresh" pill instead of reshuffling under the cursor. "I found this" box for a URL.
- **Activity**: who, which subject/event/source, state, found → new → duplicates → saved, pace. Hold reasons in plain words with the fix beside them.
- **Tags**: `kind:value` with aliases; closed kind list (`outfit`, `look`, `setting`, `shot`, `content`, `quality`, `era`, `label`, `meta`, none). Subjects, events and sources are not tags; they are links, searched with chips (`subject:`, `event:`, `source:`, `tag:`, `note:`, `age:`, `date:`). `T` focuses the tag field; suggestions recent → frequent; a nine-slot palette on keys 1–9; paint mode; chips show all / some / none of a selection; tag browser with rename, merge, alias. Parent tags later, shallow by rule.
- **Notes**: autosaving text under the image (inspector and viewer), a mark on tiles that have one, searchable including Korean, Japanese and Chinese substrings. The same field on events, sources, subjects and runs. Your note and agent remarks are separate, signed channels. Favourites move from a preference file into the store.
- Review of images stays in Facial; VV shows results, not a sorter.

</topic>

<topic id="what-agents-use" summary="Sixteen commands, VV deals the next step, manual chapter">

# 5. What agents use

Transport: dotted commands on the existing bridge, called through a small `vv` program (HTTP only). MCP is not primary; an adapter can be generated later from the same command table.

| Command | Purpose | Replaces |
|---|---|---|
| `sourcebook.next` | One work order plus lease | hand-picking, lock files |
| `sourcebook.close` | Close or release; takes no outcome | "exhausted" prose, 44 paperwork scripts |
| `sourcebook.status` | Counts, my orders, holds, backlog; `--for operator` gives five plain lines | quota reports, state writers |
| `sourcebook.registry.upsert` / `.list` | Subjects, events, accounts, site profiles, recipes | roster JSON, event appenders, ledger scans |
| `sourcebook.lead.add` | Hand in URLs, handles, publications | 7 seed builders |
| `sourcebook.find.search` | Run recipes on an engine | 21 search harvesters, 33 YouTube discovery drivers |
| `sourcebook.find.enumerate` | Walk an account, site index, id range, page | 53 gallery fetchers, 41 forum and blog crawlers |
| `sourcebook.capture.fetch` | Leads → originals on disk | importers, probes, batch prep |
| `sourcebook.capture.frames` | Video → culled frames | download, extract, 21 batch runners |
| `sourcebook.review.sheet` | Contact sheet of a selection | 14 sheet builders |
| `sourcebook.review.suggest` | Keep / drop / unsure by tile | 41 markers, 19 reject scripts |
| `sourcebook.handoff` | Send to Facial, pull decisions | `facial_project_cli.ps1` |
| `annotations.apply` | Tags and notes on anything | — |
| `sourcebook.reconcile` | Files versus records | 7 ledger repairs |
| `sourcebook.adopt` | Take over an old job folder | migration scripts |

Run control reuses `operation.get`, `jobs.inspect`, `jobs.cancel`. Network commands are always queued jobs under host budgets. Coverage and source records have no write command: they are side effects.

**VV decides the next step.** `next` returns one order in about 150 tokens: event, family, the commands to run (`do`), what closing needs (`done_when`), what exists (`have`), a request budget. `close` computes the state or refuses with `EVIDENCE_MISSING` plus the exact next command. Agents may hand in any lead, account or event; those become new orders. Recipes are rendered by VV, so junk queries cannot count toward closing. VV sometimes deals a `check` order on a closed cell to another agent.

**Client rules.** PID-checked discovery, 3 s health timeout, token never printed, actor from `VV_ACTOR`, operation id reused on retry, UTF-8 forced, bodies over 128 KiB sent from a file, output capped at 4,000 characters with a cursor, exit codes 0 / 2 / 3, `wait` sleeps as long as VV says (never less than 5 s), `doctor`, `--dry-run`, `why <item>`.

**Errors an agent can act on:** `BAD_INPUT`, `UNKNOWN_ID`, `LEASE_EXPIRED`, `LEASE_HELD`, `OP_CONFLICT`, `EVIDENCE_MISSING`, `HOST_COOLDOWN`, `HOST_BLOCKED`, `HOST_DEAD`, `BUDGET_SPENT`, `BACKLOG_FULL`, `STORE_BUSY`, `NO_WORK`, `APP_NOT_READY`; each carries one sentence and the next move. Hold reasons: `cooldown`, `needs_sign_in`, `needs_operator_decision`, `host_dead`, `budget_spent`, `review_backlog`, `disk_low`, `queue_paused`.

**Review by agents.** One sheet renderer, CPU only: 1092 px square, grids 5×5, 4×4, 2×2, at most 25 tiles, `face` mode, burned-in labels, near-duplicates side by side. Fixed reasons: `wrong_person`, `not_a_photo`, `derivative`, `low_quality`, `video_cover`, `other`. Suggestions never move files and never change the kept count. Every sheet an agent viewed stays visible to the operator with the same tile labels.

**Hand-off mechanics.** `handoff` writes the view and its list, drops `identity_gate_dir`, `identity_dedup` and `review_init` requests into Facial's command folder, stores the session id, and reads decisions back by sha256.

**Manual chapter (R14).** Nine topics of about 1,500 characters plus the command entries: what this is and the vocabulary; quick start; the loop (`next` → find → capture → sheet → suggest → `close`); what "done" means per family; finding; capturing; looking; errors and holds; other agents and the never-list (never write a fetch script, never move, rename or delete files, never read cookie or token files). The 20-line quick start in `agent_tooling.md` is carried as written. It replaces the 255 KB spec. The manual renderer needs a small extension for steps and pictures. A test asserts registered commands equal manual entries.

**Parallel agents.** Exclusivity is one work order, never a lane. Host budgets are global, so three agents cannot triple load on a site. Every written row carries actor and operation id.

</topic>

<topic id="data-model-and-naming" summary="Records, provenance chain, opaque names, dates, tags, notes">

# 6. Data model and opaque naming

```text
subject --< subject_name      subject --< subject_link >-- subject
subject --< event_subject >-- event --> place          event --> parent event
                               +--< cell[event, family, source?] --< cell_log
                               |        ^ evidence: probe --> source | publication | engine
platform <-- source --< publication >--< publication_event >-- event
                          +--< lead          +--< capture --> item(sha256) --> store
                                                 (event | unplaced reason)  +--< item_subject >-- subject
order --< run --< receipt (stamped on every row)                            +--< tagging, note
```

- New schemafull tables with fixed value lists; the legacy 74 tables and their contract check stay untouched. Feature-owned, additive `ensure_schema()` after the database-ready gate; index builds concurrent; backfills are resumable jobs, never startup work.
- **A file enters only through a capture**, which needs a publication, which needs a source. A capture needs an event or a named unplaced reason (`not_event_bound`, `undated`, `pending_pin`, `legacy_unlinked`). The unplaced count is always visible.
- One item, many captures: the same bytes found in five places give five capture rows and one file. This is cross-job de-duplication and the "why do I have this?" answer.
- Deterministic ids wherever a natural key exists (item = sha256; cells and links = compound ids), so a re-sent write is harmless. Nothing is hard-deleted; merges are pointers with undo.
- Subject: kind, names by script and locale (stage, legal, romanised, nickname, handle, hashtag, misspelling), membership links with from/to, "confusable with", birth or founding date, links to a Facial person and other outside ids.
- **Dates**: EDTF text (`2024`, `2024-05`, `2024-05?`, `2023/2024`) plus two indexed bounds and a precision. Item date ladder: embedded date → publication date → event date → capture time as upper bound only; the basis is stored. **Age at capture** is stored as min/max per item-subject link and recomputed when a date changes.
- **Tags**: new tables (`tag`, `tag_alias`, `tag_parent`, `tagging`); target is any record; origins stay separate (operator, agent, platform import, Facial import, rule), so an import never overwrites an operator tag and an operator rejection blocks re-import. Stored tags are kept as written; alias and parent effects are computed. Platform hashtags stay raw on the publication. Bulk changes (apply or remove on a selection or saved filter, "apply to everything in this publication or event", rename, merge, add parent) are one receipt each and can be undone.
- **Notes**: rows with append-only revisions, soft delete, n-gram text index.
- Carried as written from `data_model.md`: the field list per record (`entity-list`), the index and id rules (`surrealdb-fit`), the old-word mapping (`coverage-vocabulary`) and the import mapping table (`event-master-and-import`), with the renames in section 2 applied.

**Opaque naming (R7).**

- New pictures and frames: `<sha256>.<ext>` in 4,096 pre-made folders (first three hex characters), one level. Never renamed. Moving the library changes one root setting; the folder scheme is recorded per store, so a later store may use another scheme without moving files. Thumbnails sit in a parallel tree with the same key.
- Browsing happens in VV. Folders for Facial or for people are generated **views**: hard links (copy or list-only if the NAS refuses), same opaque names, at most 20,000 files, plus a list file outside the image folders (sha256, subject, event, date, age bounds, source, URL). Readable folder names only on an export you ask for.
- Because the name is the hash, Facial's path-keyed notes and tags made in a view can be read back by file name. No re-key is needed, and nothing is renamed after hand-off.
- Existing video files keep today's readable names for now (question 12). Frames point to the video by library id.
- The database is then the only key to meaning: a nightly mapping export beside (not inside) the store and a tested restore are part of the feature.
- Hash once at arrival; later checks use size and modified time. A NAS timeout sets `unreachable`, never `missing`.

</topic>

<topic id="acquisition" summary="Fetch tiers, site profiles, staying unblocked, frames, duplicates, seeding">

# 7. Sources and acquisition

**Four fixed source fields** (family, platform, route, capture kind) filled by VV from the URL and roster, never typed. Unknown hosts are stored as `other_web` plus host and listed in a report. Search engines and archives are routes: a press photo found through Naver search is `press`.

**Fetch layer, four tiers.**

| Tier | Tool | Covers |
|---|---|---|
| 1 | yt-dlp (already in VV) | Video, channel and search listings |
| 2 | gallery-dl as a bounded child process, **enumerate only** | X, Instagram, TikTok, Weibo, Pinterest, Tumblr, Reddit, Naver Blog, Fandom, Wikimedia, Lofter, Bluesky |
| 3 | VV crawler plus site profile | Press and fan galleries, image search, generic pages |
| 4 | Small code adapters | DCInside, MediaWiki API, Wayback, numbered-file probing |

gallery-dl lists media and post facts; VV downloads through its own gate, so there is one limiter, one provenance record and no tool-chosen file names. Exception: media that only loads inside the tool's session is downloaded by the tool into staging and imported by VV. Its exit codes become hold reasons; VV, not the child, waits on a rate limit; child tools get their pacing flags from the profile. The platform list is fixed; a new platform means a new site profile. Instagram stays on Instaloader and shares one account budget. Agents get no raw fetch: a site that fits no profile gets a proposed profile, which must pass a self-test and is promoted after repeated success or by the operator.

**Site profile** (two rows per site: shipped and learned): hosts, adapter, listing and extraction patterns, original-size URL rewrites, identity key, pacing, block signals, sign-in need, health check, recipes, dated dead ends, yield counters. Seed data from the census: 13 URL rules, 9 discovery shapes, 12 dead ends. The 26 kpopping scripts, 19 press scripts and the Naver rounds each become one stored profile plus a supplied list. Recipes are ranked by new items per request.

**Staying unblocked** (in scope: pacing and clean stops; never CAPTCHA solving, proxy rotation or account farms). One host gate for agents, jobs and child tools; permit key = host, plus account when signed in; per-host queues served round-robin; `Retry-After` honoured; breaker with one canary; holds stored with absolute times so a restart cannot shortcut a cooldown. Block signals include challenge text in a 200 page, a login redirect, a body shorter than declared, a JPEG without its end marker, suddenly empty listings. A challenge page means stop and tell the operator. One fixed honest header profile per host. Sign-in health check before a run. Budgets belong to VV, not agents: an agent may slow a host, never speed it past the profile. Numbers are in section 8.

**Frame lane (R6, R19).** Input is a video already in the VV library, kept, so nothing is downloaded twice. ffmpeg decodes keyframes only, scaled to 360 px, piped to VV; nothing touches disk; hardware decoding stays off. Per frame in memory: perceptual hash and blur score; keep frames that differ enough from the last kept one and, in each similar group, the sharpest. Full-resolution extraction only for chosen timestamps. A frame is (video, timestamp) first, so it can be re-made. Levels: `sparse` (default), `normal` (short videos), `dense` (operator opt-in, or a follow-up order for time ranges where Facial confirmed the subject on the sample). A video is rejected only on sample evidence, never on a thumbnail. Frames are counted separately from stills and hidden in the gallery by default. ffmpeg's scene-change and near-identical-frame filters stay as options for edited shows; a fancam is one continuous shot, so cut detection finds nothing in it. Estimated per video hour: 150–400 files and 35–95 MB against 14,400 files and 3.4 GB before.

**Duplicates.** Before download: canonical media identity from the profile (X media id, Pinterest path, decoded Naver `src`). Exact: sha256. Near: a 64-bit perceptual hash (`image_hasher`), algorithm name stored; lookup is an in-memory scan per subject. Distance 6 groups stills, 8 groups frames; groups are a review aid, a smaller copy is marked superseded, nothing is deleted. One decode at arrival gives the completeness check, size, hash, blur score and placeholder.

**Calendar seeding.** Ranked: the Obsidian store and the job 0007 registry (curated past), agency notices and official accounts (VV subscriptions give exact post dates), music-show line-ups, press photo desks, Wikidata / Wikipedia / MusicBrainz, fan wikis, community calendars, and date clusters from fansite posts (175 → 456 events in the old job). Each seed keeps source, evidence link, precision, time zone and confidence; two independent sources give "probable"; only the operator confirms.

**Archive lookups.** On 404, 410, a dead host or a vanished fansite: Wayback CDX query, largest capture per URL, original URL kept as identity plus `recovered_via`. Not used: archive.today, saving pages into the archive.

</topic>

<topic id="runtime-safety" summary="Four gates, one budgets table, write path, disk, ports, concurrency, attestation, meter">

# 8. Runtime safety

**Four gates.** Sourcebook code may touch the database, the disk, the network and child processes only through four gate functions in one small crate. A source test forbids direct calls anywhere else. The meter the operator sees reads the gates' own counters, so it cannot disagree with enforcement.

| Area | Limit | Start value | Ceiling or note |
|---|---|---|---|
| Network | Outbound connections, total | 6 | 16 |
| Network | Per page host / per image CDN host | 1 / 2 | 2 / 4 |
| Network | Pace, unknown site | 1 request per 2 s ±30%, 2,000 pages a day | learned, never below shipped |
| Network | Pace, Korean community | 4 s, 500 pages a day | |
| Network | Pace, image search engine | 3 s, 300 queries a day | |
| Network | Pace, YouTube video | 10–20 s, 20 an hour, 150 a day | shared with VV's YouTube protection |
| Network | Pace, signed-in X / Instagram | 3 s, per-account daily cap | cap value open |
| Network | Pace, Wayback / MusicBrainz / image CDN | 5 s, 1,000 a day / 1 s / 2 per s | |
| Network | Learning | −10% after 200 clean requests; ×2 after a block; 1.5 × blocked interval becomes the floor | |
| Network | Single block answer | `Retry-After`, else 30 s doubling with jitter to 6 h | |
| Network | Breaker | 3 block signals in 10 requests or 10 minutes, or one challenge page | hold 1 h doubling to 24 h, one canary |
| Network | New connections per minute | target 120, warn 300, auto-pause 600 | |
| Processes | Helpers at once; yt-dlp `-N` | 3; 2, counted as sockets | ffmpeg never gets a URL |
| Database | Concurrent store requests | 8, with a matching idle pool | |
| Database | Write queue | 4,096 bulk + 256 reserved for operator edits | |
| Database | Batch | 200 rows / 256 KiB / 500 ms | alarm if lock held 2 s |
| Database | Backpressure | 75% stops new fetch permits; full: wait 10 s, then `held` | nothing dropped |
| Database | Retry | 5 tries, 50 → 800 ms, then split; bad row to dead-letter | |
| Database | Reads | 200 rows keyset; at most 3 queries per view open | rollups, never counts |
| Database | Host counters | flushed every 30 s or 100 requests | |
| Disk | File writes, local / NAS | 4 / 2 at once; 40 / 20 MB/s | |
| Disk | Verify job | 1 worker; 50 / 20 MB/s; 500 / 50 stats per s | never on a timer |
| Disk | Folders | 4,096, one level | about 590 files each at 2.4 M |
| Disk | Free-space guard | library max(10 GB, 5%); staging 5 GB; database 5 GB | about 50 GB staging room advised |
| Disk | Thumbnails | on view: 2 workers; background: 1 worker, 5 a second | yields above 50% write queue |
| Frames | ffmpeg | 1 at once, 2 threads, low priority, GPU never | |
| Frames | Per video | at most 2,000 analysed in memory; 150 kept (300 for short single-person) | |
| Agents | Bridge | 16 connections; 2 requests a second per agent, burst 10 | no long-poll |
| Agents | Lease | 15 min, renewed by any call; 60 min cap without measured progress | fencing number |
| Agents | Open orders | 2 per agent, 4 per subject; 3 agents at once | |
| Agents | Hand-off batch / review backlog hold | 20,000 files / 2,000 unreviewed stills per subject | |
| Agents | Receipts | answered from store for 30 days; audit rows kept | |
| Control | Pause to quiet; restart warm-up | 30 s; half network budget for 5 min | |

All are settings; numbers are proposals until measured.

- **Write path.** One bounded queue, one writer thread, batched transactions, deterministic ids. A tool call returns only after its rows are committed; cursors advance in the same batch. File work first, then the database write; never file or network work inside a write. Operator edits go ahead of bulk. The 34 older engine files that bypass the write lock are untouched; retry absorbs conflicts with them. Frames get no row each: one row describes a frame set, a capture row appears only for a kept frame.
- **Disk.** The database is the file index: no scan, hash or stat on a timer; no file watchers. Downloads land in local staging (never the NAS, never the database folder); accepted when byte count matches, the image decodes to its end and the hash is new; then one move. NAS calls reuse VV's standing bounds (700 ms root check, 3 s write probe, pool of 4). An unreachable NAS holds only work aimed at that root; no silent local fallback.
- **Ports.** One shared keep-alive client; a request needs a global permit, a host permit and a pace slot. No HEAD per candidate, no ping per item. The store client's default pool (3 idle connections per host) is a likely socket-churn source today; Sourcebook caps its own store concurrency at 8.
- **Several agents.** Lease row with fencing number; expiry is checked inside the next claim, so no reaper timer and no lock files. A dead agent's order reopens with its cursor intact because VV did the fetching. The same file can never land twice: canonical URL claim, item id = content hash, final rename refuses to overwrite.
- **Attestation in plain terms.** VV keeps the notebook; agents cannot write in it. Receipts are a by-product with counters measured by the gates. Status is derived. Audit rows are append-only, each carrying the hash of the previous one; the head hash is copied daily to the diagnostics trace. Cheap re-checks: 50 captures sampled daily (5 re-hashed), rollup against indexed count on demand, page one of a random `dug` cell re-fetched, receipt totals against gate counters. Actor identity is a session token issued by the bridge: a lookup, not cryptography. Not built: signatures, Merkle trees, external timestamping.
- **Events, not polling.** The writer bumps a generation number and emits one coalesced UI event (at most every 500 ms). Allowed timers, complete list: lane safety tick 30 s; meter sample 1 s (memory only); meter trace 60 s; free space 30 s; NAS reachability 60 s per root; schedule tick 60 s; cancel flag re-read 5 s. Anything else is a defect.
- **Operator meter.** Status strip: Calm / Busy / Holding back / Paused / Blocked: site X until 14:20. Drawer: write queue, disk, sockets, per-site pace and holds, helpers, active orders, "GPU: not used". Pause: no new permits → running requests finish → helpers stop → queue drains → lease clocks freeze. Automatic holds use the same path: low disk, slow commits, 600 new connections a minute, queue full, NAS away.
- **Startup.** Database ready → Sourcebook tables → audit tail check → recovery sweep (database-driven, never a folder scan) → writer → gates and meter → lane → bridge commands. Shutdown joins Sourcebook workers and drains the writer before the existing order.
- Acceptance tests T1–T17 from `runtime_reliability.md` are carried as written.

</topic>

<topic id="architecture" summary="Crates, seams, frontend structure, sharing with Facial and CUI Studio">

# 9. Architecture

**Workspace.** A virtual manifest at `product/Cargo.toml`, flat `product/crates/*`; the three existing crates stay excluded for now, so their lockfiles and the build script are untouched.

**Crates.** The proposed 15 is kept as a ceiling, not a day-one act. A crate is created by the packet that first needs it and must have one real consumer. Two merges: the pacing crate becomes `voxvulgi_gates` (all four gates, breaker, meter); the frames crate becomes `voxvulgi_measure` (decode check, perceptual hash, blur, placeholder, frame plan), because arrival and frames share the same heavy dependency. `voxvulgi_handoff` is not created until asset discovery shows whether a shared asset already owns the manifest contract.

```text
L0 voxvulgi_kernel            ids, dates, age-at-date, target reference, vocabulary, errors
L1 voxvulgi_store_api         store trait, typed conflict, chunked writes
L1 voxvulgi_command_api       command descriptor, dispatcher, gate class
L2 subjects · calendar · sources (profiles, recipes) · captures (items, opaque naming)
   coverage (cells, work orders, depth rule) · annotations · gates · measure · [handoff]
L3 voxvulgi_acquire           enumerate, search, resolve original, download, import
L4 voxvulgi_sourcebook_commands
L5 voxvulgi_sourcebook_host   the only crate that depends on the engine; implements the ports
   vv (client binary, HTTP only)
```

Rules: dependencies point downward only; L0–L4 never name the engine, Tauri, the HTTP client, ffmpeg or the filesystem (a manifest check enforces it); a crate writes only tables it defines; boundaries use traits and concrete types; no build scripts; shared dependency versions pinned to what the engine already resolves; unsafe code forbidden by workspace lint; split at about 5,000 lines or on a heavy dependency, a second consumer or a different change rhythm. Milestone A creates twelve of these (all but `measure`, `acquire` and `handoff`), with `gates` starting as the write queue and disk gate only; so the count barely drops, and the real change is that no crate exists before its consumer.

**Seams built first.** (1) Store port: one new engine file implementing the trait for the existing client; the private query function stays private. (2) One command registry shared by the bridge and one generic Tauri command, so UI and agents run the same function. (3) A "bookkeeping write" gate class that works without queue workers but still needs token, actor, operation id and the live-actions switch. (4) One external job executor and exactly one new lane for all Sourcebook job kinds. (5) Receipts as database rows. (6) A manual fragment merged beside `agentManual.json`. Edits to the giant files are additive only, about 30 lines each per packet.

**Frontend.** `src/shared/{ui,api,agent}`, `src/features/{gallery,calendar,subjects,sources,activity,tags,notes,handoff}`, one page. Order: shared → features → page; features never import each other; component files at most 300 lines; no inline style; selection in an external store so one tile re-renders, not the grid; no new state or component library; no barrel files; each feature has one lazy entry and takes a `visible` flag; a contract test enforces imports. `LibraryPage.tsx` (7,319 lines, one 6,365-line function for five pages) is not touched until the last packet; then the 19 text-reading tests go through one source-set helper, one extraction per commit, test count never drops, and a ratchet test lets the file only shrink.

**Calendar and viewer are built in-house** on shared primitives (section 15).

**Sharing.** The three apps join by sha256 only. Shared contracts (hand-off list format, content identity, tag vocabulary, opaque-name rule) should come from the asset repository; candidates seen in a local clone: `hsscrap`, `rss`, `Ferric_Forager`, `handshake_canonical_json`, `handshake_ckc_provenance`. A proper discovery run is required before contracts are final. Storage, queue, bridge and UI stay per app. Facial needs one small later change: accept a provenance list at review start. VV never opens Facial's database, never renames after hand-off, and excludes `.facial/` and `.facial-media-retirement/` from every scan. CUI Studio's sorter copies and renames, so provenance follows it by sha256; no VV command for it is designed yet.

**Later, not in this plan:** moving engine code out (naming helpers, crawler, process runner, retry rules, store client) and unifying the workspace, each its own packet after WP-0354.

</topic>

<topic id="migration" summary="Adopting existing job folders">

# 10. Migration of existing jobs

1. **Dry run first**: report rows, files matched, files missing, hash mismatches, unlinked count.
2. **Inventory in place**, read-only, low priority, resumable: one hashing pass; files are registered at their current paths.
3. **Ledgers are hints.** Old rows become capture records with `legacy_import`; old job id and file name are kept inside VV only. Where ledgers and folders disagree, files on disk win. Review history is replayed to one fact per item; reject reasons become notes.
4. **Fresh timeline.** The 456-row registry and the Obsidian notes enter as candidates, matched or created, never silently merged.
5. **Attach images**: by event id (92 rows), then post date, then recorded event date; the rest go to the undated shelf. No image is dropped.
6. **The grid starts honest**: old images count as yield and as seen-memory; old "exhausted" claims become `partial` with the old claim kept.
7. **Roster and site knowledge** (21 accounts, URL rules, pacing, dead ends) import as data; the 579 family strings map once through a reviewed table.
8. **Frame ledgers** (176,372 rows) import as frame items with video and timestamp where recoverable.
9. **Physical move into the opaque store is a later step per job**, on approval, with a dry run and an undo journal, after Facial metadata is imported. Never delete. Scripts and cookie files are untouched.

Order: 0007 stills first; then 0007 frames; then 0004–0006 (thinner provenance: adopt accepted images, restart digging).

</topic>

<topic id="delivery" summary="Ordered work packets with dependencies, size and visible result">

# 11. Delivery

The original list had 15 packets with the first new picture arriving at packet ten, and no packet for the check and watch stages, review sheets, the client program or the X sign-in. This list has 16 packets in three milestones. **The first delivery is Milestone A: it downloads nothing new**, proves the seams and the gallery on real data, and already answers "what do we have and how deep did we dig".

| WP | Title | You can see | Needs | Size |
|---|---|---|---|---|
| 0356 | Decisions, spec change (gallery beside list), crate map, asset discovery, spikes | Illustrated plan page; spike results | — | S |
| 0357 | Seams (workspace, store port, registry, executor, single writer, receipts as rows), Subjects, `vv` client skeleton, manual stub | New page with lanes; a subject page | 0356 | M |
| 0358 | Calendar: events past and announced, vault and registry import, vault files rewritten | Karina's timeline: year strip, month, list; quick add | 0357 | L |
| 0359 | Gallery: media address, item records, grid, viewer | Real grid and large viewer | 0357 | L |
| 0360 | Adopt job 0007 stills in place | Old pictures by event; undated shelf; mismatch report | 0358, 0359 | M |
| 0361 | Tags and notes | Tag and note under a picture and a video | 0359 | M |
| 0362 | Sources, coverage grid, work orders | Honest events × families grid; source ledger | 0358, 0360 | M |
| | **Milestone A: see** | | | |
| 0363 | Network and process gates, holds, meter, pause | Status strip and pause button | 0357 | M |
| 0364 | Find: enumerate and search with profiles and recipes | Leads per order; cells change state | 0362, 0363 | L |
| 0365 | Fetch: originals, staging, checks, opaque store, mapping export | New pictures land on events; Inbox | 0364, 0359 | L |
| 0366 | Tool adapters: gallery-dl child, video listings, X sign-in | Fan-account cells fill | 0365 | L |
| 0367 | Frame lane | Frames in the gallery with a link to the moment | 0365 | M |
| | **Milestone B: dig** | | | |
| 0368 | Review sheets, suggestions, hand-off to Facial and back | "Sent 412, 380 kept" | 0365 | M |
| 0369 | Check and Watch: thin flag, blind check, dig windows, catch-up, dials, lanes view | Thin cells, catch-up strip, two dials | 0364 | M |
| 0370 | Migration II: 0007 frames, jobs 0004–0006, optional move into the opaque store | All old jobs visible; folders anonymised after approval | 0360, 0365 | L |
| 0371 | Media Library on the new gallery; split `LibraryPage`; tags and notes in the archivers | New main library | 0359, 0361 | L |
| | **Milestone C: close the loop** | | | |

Every packet: contract plus refinement with research and red-team, manual entries and agent declarations in the same packet, proof on an isolated `--agent-headless` profile (capabilities → command with operation id → independent read of rows → navigate, audit, snapshot, dump). Network packets prove against a local fixture server; 0365 and 0366 add one bounded live canary. No existing code moves until WP-0354 closes.

Decide before 0356 starts: the name (question 1), the event owner (question 2), the gallery spec change (question 18), starting beside the open packets (question 17); inside the team: the table upgrade rule (settled, section 6) and reuse of shared assets (T14).

</topic>

<topic id="risk-register" summary="One register of failure scenarios and controls">

# 12. Risks and failure scenarios

| # | Scenario | Control |
|---|---|---|
| 1 | Agent closes a cell early or games closing | Computed state; VV-rendered recipes; blind check; operator miss test |
| 2 | Yield estimates wrong, thin flags flood | Sorted capped list; waivers tune the estimate |
| 3 | Agents write scripts again | Only VV names and stores captures; an eval counts scripts |
| 4 | Everything dumped into "unplaced" | Visible counter; threshold on closing |
| 5 | Wrong event, wrong subject, wrong merge | Links carry basis and state; found-first events stay unverified; merge is a pointer with undo; undated shelf instead of a guess |
| 6 | Calendar seed is the wrong person | Evidence link; unconfirmed until ticked |
| 7 | Site blocks VV; block cascade | Host gate, breaker, canary; dealing skips that family; honest `blocked` |
| 8 | Sign-in expires or the platform limits the account | Per-account budget; hold on first warning; other hosts continue |
| 9 | Operator browses the same site | Conservative starts; breaker reacts |
| 10 | Site changes, extractor yields nothing; stale profile | Health check, zero-yield alarm, pinned tool version, `recheck_after` |
| 11 | Truncated file accepted | Length and end-marker check in staging; later full copy supersedes |
| 12 | Database write storm; poison row | One writer, batches, backpressure; split and dead-letter |
| 13 | Socket exhaustion; poll storms; bridge flood; per-item round trips | Shared client, connection meter, auto-pause; server-set waits; per-agent rate limit; batch calls only for lists |
| 14 | Disk fills; database disk saturated | Free-space guards; commit-time alarm; automatic hold |
| 15 | NAS slow or offline | `unreachable` state; local cache for thumbnails; hold only that root |
| 16 | Frame flood; cap hides the good moment | Kept-frames-only rows; per-video cap; density levels; re-extract by timestamp |
| 17 | Database lost, names are meaningless | Nightly mapping export beside the store; restore drill |
| 18 | Hard links refused by the NAS | Copy view or list-only hand-off |
| 19 | Facial notes orphaned | Name = hash; import Facial metadata before any move; no rename after hand-off |
| 20 | Suggestions read as truth downstream | Hand-off list carries state and origin; only confirmed counts |
| 21 | Operator note lost to an agent write | Separate signed channels; revisions |
| 22 | Agent dies mid-order; stale agent writes late; order too large for one context | Lease expiry; fencing number; VV-held cursor; an order is one event × one family and progress survives the lease |
| 23 | Gallery: scroll floods requests, empty snapshots, audit overflows, 1 M selected | Placeholder while scrolling, load after 120 ms idle; CORS set-up, proof checks pixels; one action per tile; bulk as a job with count first and undo |
| 24 | Media address becomes a file-read hole | Ids only, GET only, fixed tier list |
| 25 | Two calendars | VV is master; vault is rewritten output |
| 26 | Open packets WP-0351..0355 edit the same giant files; a later lockfile merge silently changes a dependency | Additive-only budget; no moves before WP-0354 closes; existing crates stay excluded, unification is its own packet with a dependency-tree diff |
| 27 | Feature crates drift toward the engine; SQL spreads; crate count balloons | Manifest check; table ownership; cap 15 with a stated reason per crate |
| 28 | Each crate adds a poller or lane | One lane, one executor; allowed-timer test |
| 29 | Bridge and UI commands drift; manual drifts | One registry; equality test |
| 30 | Seams built speculatively | 0357 ships with Subjects as its real consumer |
| 31 | Limits too tight; pause loses work; clock change | Every hold names its limit and value; drain and cursors; expiry checked in the claim, monotonic time for pacing |
| 32 | Date maths errors | Day-granular events, stored zone, tests for DST and unknown precision |
| 33 | Deep dig takes days and looks stuck | Progress, expected time and "why is it slow" in one line |

</topic>

<topic id="quality-of-life" summary="Merged quality-of-life list">

# 13. Quality-of-life list

- **Looking**: tile-size slider and Ctrl+wheel remembered per view; Space quick look; "New only"; dark viewer; jump to date or event; pinned saved views; `?` shortcut sheet; plain labels with detail behind "Details"; no raw long paths in rows; "75 new, refresh" pill.
- **Knowing**: "Why do I have this?" panel; unplaced counter; calendar coloured by coverage; per-source scorecard; "hosts without a profile" and "duplicate-only sources" reports; calendar entries showing which families are still empty; "while you were away" digest.
- **Steering**: "I found this" box; pin or boost a subject, era or event kind; reorderable queue preview; one-button catch-up; pause safe at any time; pause one host; Depth and Flow dials with history.
- **Waiting**: "why is nothing happening" list with resume times; "next attempt at" instead of retry loops; hold strip with the fix beside it.
- **Editing**: undo toast instead of confirm dialogs; event merge and split; merge with undo for subjects, events, sources; saved filters as reproducible hand-off definitions; date and age chips; era filters; calendar feed import.
- **Media**: "more frames around this one" (±5 s); "look in the archive" on a dead link.
- **Agents**: `vv doctor`; `--dry-run` showing queries and request count; `--for operator` summaries; recipe yield ranking; `why <item>`.
- **Build**: crate tests in seconds without the speech engine; one command name for UI, agent and manual; Sourcebook jobs appear on the Jobs page for free; fonts bundled locally instead of fetched.

</topic>

<topic id="gaps-in-operator-ideas" summary="Where the operator's ideas needed changing or completing">

# 14. Gaps found in the operator's ideas

1. **Calendar first cannot be finished first.** It stalled imports before, and most events were found by digging. Map to a floor, then Sweep; timeline and digging feed each other.
2. **Events do not cover everything.** Selfies, adverts, scans, lookbooks and pre-debut photos need month buckets and an "unplaced" lane.
3. **"Dig every site" has no end** unless "done" is defined per family; that definition is the real fix for R5.
4. **Depth and not getting blocked pull against each other.** A deep dig takes days at a safe pace; progress must be visible.
5. **Blocks cannot be dug through.** An honest `blocked` beats a false `dug`.
6. **Review capacity is the real limit**, not scraping speed.
7. **No "seen / unseen" idea**, so new results cannot be told from old.
8. **No fixed family list**, so no roll-up is possible.
9. **Date precision, time zone and the basis of a picture's date are unstated**; capture date is not the picture's date, and age filters need the basis.
10. **Two event stores** would give two calendars.
11. **Opaque names make the database the only key**; record and file must be written together, backed up and restorable. Folders are unreadable to agents too.
12. **R7 collides with VV's video file names**, which carry channel and title.
13. **One picture can show several subjects and come from several sources**; group events serve several subjects. Folders cannot express that; dig once, split by identity in Facial.
14. **Fan content gets deleted**; archive lookups and capture time matter.
15. **Frames are the largest disk and write load** and need the video kept.
16. **The best source in job 0007 was X**, and VV's sign-in window covers YouTube, Instagram and TikTok only.
17. **Public calendars miss fan signs and airports.**
18. **Attestation proves what VV did, not who is in the picture**; that stays with Facial.
19. **VV's existing YouTube and Instagram lanes do not pass the new gates**; a shared site budget is needed.
20. **"Small crates" alone does not stop growth**: the giant files grow through command lists and page modes. New tables had no upgrade path.
21. **The manual shows one paragraph per topic**; a picture-led chapter needs a small extension.
22. **VV is light-theme only**; pictures are judged better on a dark surface.
23. **Facial keys tags by path**, so tag sharing needs sha256 joins.

</topic>

<topic id="decisions-this-round" summary="Decisions with losing options, and items set aside">

# 15. Decisions taken in this round

| # | Decision | Why | Losing option |
|---|---|---|---|
| D1 | Name: Sourcebook (pending question 1) | Covers sources, bookkeeping and all four subject types | Chronicle, Sourcing Desk, Scout, Dossier, Trove |
| D2 | Eight stages; cell states `untouched / working / partial / dug / blocked / not_applicable` + stop reason + thin flag | "Exhausted" is the discredited word; `partial` is needed between working and dug | UI's five states; data model's `exhausted`; tooling's `done / dry / saturated` as states (now stop reasons) |
| D3 | Family = who published (8 + unknown); platform, route, capture kind separate; grid stored per source, shown by family with a platform toggle | Only split that rolls up; search and archives are steps, not columns | Workflow's 12 mixed columns; data model's 10 |
| D4 | VV is the master event store; the vault is imported once, then rewritten by VV; the weekly timeline skill writes proposals to VV | Only VV can join events to captures and coverage | Vault as master with VV linking (Facial digest); two-way sync |
| D5 | Agents drive the operator's normal running app through the bridge; "headless" means no window, keyboard or mouse use. Isolated `--agent-headless` copies are for proofs only | An isolated copy has its own data the operator never sees; project rules refuse a hidden start on the standard data folder | Agents on an isolated copy with later merge |
| D6 | `sha256.ext`, 4,096 folders, one level, never renamed; views by hard link; existing videos keep their names for now | Changing the split later moves every file; 65,536 folders are mostly empty | Two-level fan-out (runtime); ULID names; readable folders; "rename once before hand-off" (workflow) |
| D7 | One budgets table: acquisition's values start, runtime's are ceilings; breaker trips on requests or minutes | The two reports answered different questions | Either set alone |
| D8 | No long-poll; server-set wait of at least 5 s; bridge gets a connection cap and per-agent rate limit | Bridge has 5 s socket timeouts and a thread per connection | Long-poll up to 20 s (runtime) |
| D9 | Lease 15 minutes, 60-minute cap; 3 agents at once | Agents think between calls during review; review capacity is the limit | 10 minutes; 4 agents |
| D10 | Crates: 15 is a ceiling; created with first consumer (twelve in Milestone A); pacing → gates, frames → measure, handoff deferred | Empty crates are speculation; the gates need one home; the operator asked for small crates, so no merging of record crates | 15 crates on day one; separate `vv_budget`; fewer, larger record crates |
| D11 | 16 packets, three milestones; first delivery adopts job 0007 and downloads nothing | Earliest visible value, real-scale proof, no block risk | Migration at position 14 |
| D12 | Calendar and viewer in-house, with a time-boxed spike and named fallbacks (FullCalendar MIT core for month and list; yet-another-react-lightbox) | Every control must be declared to the agent bridge; lane views are paid elsewhere; the filmstrip must virtualise over the same query | Library first |
| D13 | gallery-dl as a separate pinned child process, enumerate-only, arriving in WP-0366; shipped in the offline payload as its own executable with licence text; feature degrades without it | Replaces about 100 scripts; never linked into VV | Rewriting extractors; letting it download; no gallery-dl |
| D14 | New tag tables; old four stay and are re-pointed (provisional) | Old tables are library-only and unwritten | Existing tables plus side tables (architecture) |
| D15 | Item = new sha256-keyed record, with a link to a library item where one exists (provisional) | Content identity is the cross-app join | Captured images as plain library items |
| D16 | Receipts are database rows; one hash chain | A file per operation will not scale | Receipt files; signatures |
| D17 | Thumbnail files are lazy; only the placeholder, hash and blur score are made at arrival | Keeps disk writes off the import path | Thumbnail file at arrival |
| D18 | Near-duplicates: VV groups, Facial and the operator decide | R2 | Auto-reject |
| D19 | Sparse frames by default; dense only by opt-in or on ranges Facial confirmed | Disk and review load | Whole-video dense extraction |
| D20 | One writer thread for all Sourcebook tables | Simplest backpressure | One writer per table family |

**Set aside (with reason).** MCP as primary transport (definition cost; adapter later). A "run my script" command and raw fetch for agents (evidence leaves VV). One command per site (script sprawl). Justified-row gallery (needs every aspect ratio first). 1–5 stars (heart plus tags; question 21). A `campaign` record (subject plus pins and dials may suffice; round 2). XMP/IPTC sidecars (would put the link back beside the file). Live queries, file watchers, an async runtime in the engine, widening the Windows port range, relaxing database sync (each rejected by the runtime report with cause). PySceneDetect, a BK-tree index, `img_hash`, archive.today, third-party reader mirrors, browser automation by default. A Tauri plugin per feature (second definition per command). App-wide dark theme (viewer surface only for now). A `large` 1932 px sheet (optional later). Engine strangler steps and workspace unification (later packets). Adopting `hsscrap` contracts (pending discovery). Old jobs restarted from zero; inventory-first; fixed per-event quotas; exact recall percentages.

</topic>

<topic id="open-technical-questions" summary="Round 2 questions, each assigned to a role">

# 16. Open technical questions for round 2

| # | Question | Role |
|---|---|---|
| T1 | Is a captured picture also a `library_item`, and how does the Media Library show Sourcebook items (D15)? | data model + architecture |
| T2 | Shapes and row counts of the four existing tag tables; confirm D14 | data model |
| T3 | Replay job 0007's 705 matrix rows on the 8-family grid: is resolution enough, or must fansite and fan_account split by platform by default? | workflow + acquisition |
| T4 | Vault JSONL shapes: can VV rewrite the four files without loss, and how does the weekly timeline skill hand proposals to VV? | data model + workflow |
| T5 | How do the existing YouTube, Instagram and TikTok lanes share one (host, account) budget with the new gate without rewriting them? | runtime + acquisition |
| T6 | Where does the single writer live given table ownership per crate; does the store port expose intents or SQL? | architecture + runtime |
| T7 | Bridge changes needed for D5 and D8: bookkeeping gate class, receipts as rows, connection cap; can the normal profile start minimised? | agent tooling + architecture |
| T8 | Spikes: WebView2 caching of the media address; snapshot fidelity on image grids; hard links on the real NAS; query plans at 3 M rows; write throughput on a profile copy | UI + data model + runtime |
| T9 | Thumbnail rates: does "2 workers on view" meet "first tiles under 1 s" without hurting imports? Default cache cap? | UI + runtime |
| T10 | gallery-dl: licence reading for bundling, provisioning path, and the payload step under `offline-installer-runtime/GUIDE.md` | architecture + acquisition |
| T11 | Hand-off to CUI Studio's sorter: same list format, which command? | agent tooling |
| T12 | Does the existing Image Archive lane move onto the opaque store, and when? | data model + UI |
| T13 | Final table count (about 26 with orders, leases, holds, profiles, recipes, rollups) and whether `campaign` is needed | data model |
| T14 | Asset discovery with fetch: which of `hsscrap`, `rss`, `Ferric_Forager`, canonical JSON are reused | architecture |
| T15 | Per-account daily caps for signed-in X and Instagram; adding X (then Weibo, Pinterest, Naver) to the sign-in window | acquisition |
| T16 | Can one lane claim serve separate network and CPU budgets? | architecture |
| T17 | Expected-yield model per event kind and the exact "thin" threshold | workflow |
| T18 | Contact-sheet token rules for non-Claude models; `face` mode without identity models in VV | agent tooling |

</topic>

<topic id="operator-question-pool" summary="25 plain questions with defaults, ranked by impact on the plan">

# 17. Operator question pool

| # | Question | Default |
|---|---|---|
| 1 | What should the feature be called: Sourcebook, Chronicle or Sourcing Desk? | Sourcebook |
| 2 | You keep idol timelines in Obsidian. May VV become the one calendar and rewrite those files itself? Do you edit them by hand? | Yes; no hand edits in the vault |
| 3 | First delivery shows old job 0007 inside the new book and downloads nothing new. Acceptable? | Yes |
| 4 | Old jobs: register files where they are now, and reorganise folders into meaningless names later, job by job, with your approval? Start with 0007? | Yes; 0007 first |
| 5 | May VV use your own signed-in X account to read fan accounts, slowly? X could limit that account. Later Weibo, Pinterest, Naver. | Yes for X |
| 6 | VV works slowly on purpose (about one page every two seconds per site) and waits hours or a day when a site pushes back, working elsewhere meanwhile. A deep dig takes days. Acceptable? | Yes |
| 7 | How thorough by default? | Stop when three tries in a row find almost nothing new and a second agent finds little extra |
| 8 | May an agent's keep/drop suggestion ever become final without you looking? | Never |
| 9 | Pause digging when the pile of unreviewed pictures gets large? | Yes, at 2,000 per subject |
| 10 | From videos: keep only the frames that pass the cull (at most 150 per video, 300 for short single-person videos) and keep the video itself within a disk limit you set? | Yes |
| 11 | How many agents may work at once? | 3 |
| 12 | Should video files also get meaningless names, or only pictures and frames? May exports you ask for use readable folder names? | Pictures and frames only; readable names only on your export |
| 13 | Age and date filters: leave pictures with an unknown date out of age-filtered hand-offs (and show how many)? In group pictures, consider everyone identified? | Yes; yes |
| 14 | Dig again 1, 7, 30 and 180 days after an event? | Yes |
| 15 | Pre-fill the calendar from public schedules as "unconfirmed" entries you tick? | Yes |
| 16 | Dig group events once for all members? | Yes |
| 17 | Five earlier VoxVulgi jobs are still open. Start this beside them? | Yes; new work only adds new files |
| 18 | After the calendar, see the picture gallery first, or tags and notes first? Should the main Media Library switch to the new gallery only after it has proven itself, opening as pictures for images and lists for video? | Gallery first; switch after |
| 19 | Should VV be able to stay open quietly (minimised) so agents can work while you do other things? | Yes |
| 20 | New results grouped by event or by agent run? When a run ends, is a line in the app enough? | By event; app only |
| 21 | Favourite heart only, or 1–5 stars as well? | Heart only, plus tags |
| 22 | Show agents' remarks next to your own notes, clearly marked? | Yes |
| 23 | Large viewer on a dark background? | Yes |
| 24 | Calendar dates in the event's local time, your time on hover, week starting Monday? | Yes |
| 25 | May Facial get one small change later so it can read VV's hand-over list? | Yes |

Settled without asking (told, not asked): VV stops collecting by itself when a disk is nearly full; after a restart it continues gently; 6 connections at once; about 50 GB staging room on the local disk.

</topic>

<topic id="requirement-coverage" summary="R1 to R22 against the draft">

# 18. Requirement coverage

| Req | Answered in | Gap |
|---|---|---|
| R1 manager, bookkeeper, tools | 3, 5, 8 | — |
| R2 sorting stays in Facial; CUI Studio | 5, 6, 9 | CUI Studio hand-off not designed (T11) |
| R3 mechanical source tracking | 2, 6, 7 | Family resolution to be replayed (T3) |
| R4 calendar first, then dig | 3, 4, 7 | Changed: map to a floor, then sweep |
| R5 depth | 3, 5, 8 | Yield model and thin threshold open (T17) |
| R6 frames with existing modules | 7, 8 | Shared budget with archiver lanes (T5) |
| R7 opaque names | 6, 10 | Videos keep names (question 12); old folders anonymised only after the approved move |
| R8 future appearances | 3, 4 | — |
| R9 tags, later archivers | 4, 6, 11 (0361, 0371) | Old tag tables unverified (T2) |
| R10 notes | 4, 6 | — |
| R11 challenge ideas | 14, 15 | — |
| R12 single primitives | 5 | Replay proof of ten past events not yet run |
| R13 headless but visible | 4, 5, D5 | Minimised start unverified (T7) |
| R14 manual | 5, 9 | Renderer extension needed |
| R15 name | 2 | Operator choice |
| R16 blocking, disk, ports, backpressure, attestation, concurrency | 7, 8 | All numbers unmeasured |
| R17 gallery revamp | 4, 9, 11 (0359, 0371) | Spec change must land first; main library switches last |
| R18 small crates | 9 | Size rule is a project convention |
| R19 GPU | 7, 8 | None used |
| R20 question count | 17 | 25 questions |
| R21 migration | 10, 11 (0360, 0370) | Vault and ledger shapes not inspected |
| R22 tool evidence | 5, 7 | — |

</topic>

<topic id="unverified-claims" summary="Claims carried without verification">

# 19. Unverified claims carried in this draft

- **Numbers**: every budget, throughput target, frame cost estimate and cache size; the "about 72 exist" overlap estimate is a flag only; late-upload timing (day 1 / 7 / 30 / 180) rests on the operator's observation.
- **VV internals**: store-client pool behaviour on the pinned version and today's socket churn; database sync mode and server-side retry on the pinned binary; engine recovery of running jobs; shapes of the provenance tables, the four tag tables and the digest cache; whether one lane claim serves two budgets; whether the normal profile can start minimised; bridge keep-alive; tool provisioning for a new child program; contents of the 19 text-reading tests.
- **Platform and tools**: WebView2 caching of custom-scheme replies; snapshot fidelity on image grids; hard links over SMB on the operator's NAS; query-planner behaviour at 3 M rows; cross-field checks and the text tokenizer in the pinned database; Tauri handling of glob workspace members; dependency inheritance through outside-workspace paths.
- **External**: gallery-dl exit-code combination and the GPL reading for bundling; Wayback raw-bytes form and numeric limits; Weverse web calendar, music-show line-ups, Namu Wiki terms; image token rules of non-Claude models; whether yet-another-react-lightbox controls can carry VV attributes.
- **Sibling apps**: the vault's file shapes and contents; frame-time fields in the old YouTube ledger; whether `FACIAL_WORKSPACE_ROOT` leaves a running Facial window untouched; asset catalog freshness (local clone, not fetched).
- **Not inspected by anyone**: Eagle licence, Google Photos, Adobe Bridge; Hydrus, Immich and PhotoPrism licences; Spacedrive's layout; several fan-archive and protocol pages that returned 403 or 404.

</topic>
