---
file_id: sourcing-manager-planning-20261203-round-1-ui-frontend
file_kind: research_report
updated_at: 2026-12-03
role: ui_frontend_researcher
round: 1
authority: none (planning input; code and governance files are canonical)
---

<topic id="recommendations" summary="Ten recommendations, each with why, reuse, risk, proof">

# UI / front-end, round 1

| # | What | Why | Reuses | Risk → mitigation | Proof |
|---|---|---|---|---|---|
| U1 | **Thumbnails over an app media protocol**, not IPC. Register one async custom scheme (`register_asynchronous_uri_scheme_protocol`), URL built with `convertFileSrc(key, "vvmedia")`, addressed by **item ID + tier**, never by path. Reply from a small bounded worker pool with `Cache-Control: immutable` and the exact window origin in `Access-Control-Allow-Origin`. | Today: one `invoke` per tile, base64, 2 at a time, 64-entry cache. Tauri's built-in asset protocol is not the answer for tiles: its handler sets no `Cache-Control` and blocks its thread on the file read (tauri 2.9.1 `protocol/asset.rs`), and VV's scope is empty, so each file needs a `media_asset_allow` call first (`MediaLibraryPlayback.tsx:10`). | Disk thumbnail cache, `ThumbnailPreview`, asset protocol stays for the full-size original in the viewer. | WebView2 may not cache custom-scheme replies (UNVERIFIED; Microsoft feedback thread unresolved) → small in-memory byte cache in the handler; spike before committing. Cross-origin images can blank `html2canvas` snapshots (`useCORS` defaults to false) → CORS header + `crossOrigin` on `<img>` + `useCORS:true`. | Headless: scroll 10k tiles, count handler hits and time-to-picture from trace rows; snapshot must contain real pixels. |
| U2 | **Three picture tiers**: a ThumbHash placeholder stored on the row (arrives with row data, no request); grid tier 320 px short side; viewer tier 1600 px long side, made on first open. Lazy, CPU only, capped cache with a setting. | Field pattern: Immich = blurred thumbhash + small WebP + large preview (1440p default); PhotoPrism = 224/500/720 tiles at index, larger on demand, hash-sharded paths. Current cap 512 MiB holds only ~50k tiles. | ffmpeg thumbnail path for video; `sha256_of_file`. | Disk growth at 2.4 M files (≈25 GB at ~10 KB) → lazy only, LRU cap, never bulk-generate (spec `:91`). Encoder choice (JPEG vs WebP) belongs to the backend role; the UI is format-blind. | Cache-size counter stays under cap during a 100k scroll run. |
| U3 | **Bucketed gallery query**: counts per month/event first, rows per bucket on demand; selection stored as "filter + exceptions", not an ID list. Own projection permit. | `library_collection_snapshot` returns every ID in one call and one projection runs app-wide; millions of UUIDs will not travel. Immich loads by time bucket; Hydrus documents trouble above ~40k files in one page. | `VirtualCollection`, `usePagedRows`, scroll adapter. | Backend work → flagged for backend role. | Open a 1 M-row scope headless; first tiles < 1 s; memory flat. |
| U4 | **Gallery = uniform tile grid** (whole image visible by default, "fill" optional), size slider, plus Viewer, Compare, Survey, filmstrip, inspector. No cards: a tile is the picture itself. | Uniform tiles make scroll position plain arithmetic at any size; justified rows (Immich, react-photo-album) need every aspect ratio first. | TanStack Virtual (already a dependency), inspector pattern, saved views. | Portrait images waste space → "fit/fill" toggle. | Six GUI checks from build rules via `/agent/ui_audit` + snapshot at three tile sizes. |
| U5 | **Build the viewer in-house** on shared primitives. | Every control must carry `data-agent-action-id`; the filmstrip must virtualize over the same million-row query; Compare needs linked zoom/pan. Library viewers solve touch gestures VV does not need. | `VirtualCollection` for the filmstrip. | Re-inventing → fallback is yet-another-react-lightbox (3.33.1, MIT, React 19) if the spike overruns. | Agent drives next/previous/zoom/compare by action ID, no native input. |
| U6 | **One Calendar lane, four views, built in-house** on CSS grid: year heat strip, month grid, agenda list, subject swim lanes; one shared date cursor and filter. | No library gives heat strip + coverage glyphs + lanes under a permissive licence, and none lets VV declare its controls (see field notes). | `VirtualCollection`, native date input, lane tabs. | Date maths bugs → events are day-granular; store zone; test DST and unknown-precision dates. Fallback: FullCalendar MIT core for month/list. | Headless snapshot of each view on seeded events; agent adds an appearance by action ID. |
| U7 | **Coverage glyph**: one small segmented bar per event, one segment per source family, five states (not started, in progress, dug dry, saturated, blocked) by shape and colour, plus the image count. Full **coverage matrix** (events × source families) in Sources. | Directly attacks R5: in job 0007 seven of eight platform columns stayed "not started" on all 456 events and nobody could see it. | Controlled states from the data model role. | Colour-only reading → pattern + tooltip text. | Matrix cell counts equal backend counts for a seeded job. |
| U8 | **Tags and notes as two shared primitives** (`TagInput`, `NoteField`) used on images, events, sources, subjects and runs; keyed by item ID, never path. | Facial's path-keyed notes are orphaned by renames; R9 wants later reuse in the video, Instagram and TikTok archivers. | Existing `tag` tables, search "Matched tag". | Agents overwrite operator text → operator note and agent remarks are separate, attributed channels. | Bulk-tag 10k selected items headless; undo; counts match store. |
| U9 | **Inbox + Activity** driven by one shared feed for the whole feature. | R13; avoids the per-surface polling loops that hurt VV before. | `activity.ts`, `FailureExplainer`, `failureStates.ts`, sign-in window. | Feed stalls → "last updated" stamp and manual refresh. | One timer/subscription visible in a dump while three lanes are mounted. |
| U10 | **New code lives in `src/features/*`; `LibraryPage` is not touched in phase 1.** One new top-level page with lanes. | 19 tests read `LibraryPage.tsx` as text; nine nav buttons already wrap. | `ArchiverLaneTabs`, page checklist in the digest. | See decomposition topic. | Line-count ratchet test. |

</topic>

<topic id="gallery" summary="R17 design and the exact spec change">

## Gallery (R17)

```
+--------------------------------------------------------------------------+
| [Scope: Karina > 2024 > MMA red carpet]  Search____  Size --o--  Fit|Fill |
| Sort v  Filters v  [New only]  Select  |  Grid  Viewer  Compare  Survey   |
+-------------+-----------------------------------------------+------------+
| SCOPE       | 2024-11  MMA red carpet            87 images  | INSPECTOR  |
|  Inbox (75) | [img][img][img][img][img][img]             |Y | [preview]  |
|  Subjects   | [img][IMG][img][img][img][img]             |E | Where from |
|  Events     | 2024-10  Airport GMP               41 images |A |  Subject > |
|  Sources    | [img][img][img][img][img][img]             |R |  Event >   |
|  Tags       |                                             |S |  Source >  |
|  Saved views|                                             |  |  Captured  |
|             |                                             |  | Tags [+__] |
|             |                                             |  | Note ____  |
+-------------+-----------------------------------------------+------------+
| 2 selected of 87 | Tag  Add to event  Favourite  Send to Facial | Undo    |
+--------------------------------------------------------------------------+
Viewer:  [<]        large image, wheel = zoom, drag = pan        [>]
         filmstrip: [ ][ ][#][ ][ ][ ][ ][ ]      12 / 87     note | tags
```

- **Modes** (Lightroom's proven set, shortcuts verified on Adobe help): Grid `G`, Viewer `E`/Enter, Compare `C` (two panes, linked zoom/pan), Survey `N` (3–8 selected). Esc steps back.
- **Selection**: click, Shift-range, Ctrl-toggle, rubber band, "Select all N matches" as a filter-based selection. Bulk: tag, untag, favourite, link to event/subject, hand off to Facial. Delete keeps today's in-window question and is not agent-operable.
- **Inspector "Where it came from"**: Subject → Event → Source → page link → run → capture date, age at capture. Every line is a link that re-scopes the gallery.
- **Date scrubber** on the right edge with year labels and event ticks (Google Photos / Immich pattern).
- **Agent budget**: the audit caps at 1,500 elements, so a tile exposes exactly one action (`gallery.item.open.<id>`); everything else lives in the toolbar and inspector. Grid declares `data-agent-scroll-region` with total and rendered counts.
- **Layout**: one scroller only (today the page and the list both scroll) and a compact header on this page (snapshots show chrome using ~40% of the window).

**Spec change needed** (`governance/spec/PRODUCT_SPEC.md`), before any build:

1. `:674` replace "Media Library is list-first with an optional bounded grid view" with: "Media Library offers two equal layouts over the same canonical query, Gallery and List. Gallery is the default when the scope is images; List is the default for video and audio. The layout is saved per view. Gallery is a virtualized grid of borderless picture tiles with a viewer, compare and filmstrip; it is not a card stack."
2. `:202-203` align the same way (list stays the default for video archives).
3. `:91` / `:187-188` add: thumbnails are tiered, generated lazily for the visible neighbourhood, served through the app media protocol, cache size configurable.
4. `:671` extend "favorites are metadata keyed by item ID" to tags and notes.
5. `build_rules.md` "No More Cards": add one line that a picture tile in a gallery grid is not a card.

</topic>

<topic id="calendar" summary="R4 and R8: one surface for past and future">

## Calendar and timeline (R4, R8)

```
+--------------------------------------------------------------------------+
| Subject: [Karina x] [+]   Type v   Coverage v   | Year  Month  List  Lanes|
| Quick add: [ karina 14 dec 19:00 MMA, Seoul____________________ ] Enter  |
+--------------------------------------------------------------------------+
| 2019 ..........................  pre-debut                                |
| 2020 .......::....#.....:.....#  debut                                    |
| 2024 .:#..#:.##..:.#..#:..#.#:.  # deep  : partly dug  . known, not dug   |
| 2026 .:#..#:.##..:.#..#:[today] o  o     o   o = announced, not happened  |
+--------------------------------------------------------------------------+
| Dec 2026                                    | 14 Dec  MMA red carpet      |
| Mo Tu We Th Fr Sa Su                        | Seoul, 19:00 KST, announced |
|  .  1  2  3  4  5  6                        | Coverage [##:.x.. ] 0 images|
|  7  8  9 10 11 12 13                        |  X fansites   not started   |
| [14]15 16 17 18 19 20                       |  Press        not started   |
|  o MMA                                      |  Instagram    blocked: sign |
|                                             |               in needed [>] |
+--------------------------------------------------------------------------+
```

- **Year heat strip**: one row per year from pre-debut to now, future shown as outlines. This is the "how complete are we" picture.
- **Month grid**: event chips with the coverage glyph. **List (agenda)**: date, event, place, coverage, images landed, next action; the workhorse and the easiest view for agents. **Lanes**: one row per subject or group member, bars for events and eras, for comparing members and spotting gaps.
- **Adding an appearance in seconds**: (a) the quick-add line parses name, date, time, title, place into chips, Enter saves; (b) click a day for an inline row; (c) paste the announcement link and the agent fills the rest for approval. Date precision (exact / day / month / unknown) and "undisclosed" are first-class.
- **Catch-up**: when an announced date passes, the event moves into a "Happened, not dug yet" queue shown in the Inbox.
- Facial already has a Timeline tab over an Obsidian event store. The UI here is store-agnostic; who owns the event data is for the data-model role, but the operator must see one calendar, not two.

</topic>

<topic id="tags-and-notes" summary="R9 and R10">

## Tags and notes (R9, R10)

- **Shape**: `kind:value` tags (person, outfit, event, hair, shot) with aliases; parent tags later. Hydrus (namespaces, siblings, parents) and TagStudio (aliases, parent tags, categories) agree on this shape.
- **Fast entry**: `T` focuses the tag field for the current selection; suggestions ranked recent → frequent, with counts; Enter adds; new tags are created inline. A nine-slot **tag palette** on keys 1–9. **Paint mode**: pick a tag, then click or drag over tiles.
- **Bulk**: chips show all / some / none of the selection; one click resolves.
- **Tag browser**: tree by kind with counts in the scope rail; click filters, Ctrl-click adds, Alt-click excludes; rename, merge and alias in a table.
- **Notes**: autosaving plain text under the image in the inspector and viewer, a small mark on tiles that have one, searchable. The same field appears on events, sources, subjects and runs. Operator note and agent remarks are separate and signed.
- Favourites move out of the preference JSON array into the store.

</topic>

<topic id="headless-visibility" summary="R13: agents headless, operator sees results">

## Seeing what agents did (R13)

- **Activity strip** (always visible on the page) and **Activity lane**: who, which subject/event/source, state, found → new → duplicates → saved, pace.
- **Inbox**: new items since last look, grouped by event (run as second level): "MMA red carpet: 12 → 87 images, +75 new, 140 duplicates skipped, 6 held", a 12-tile strip, **Review** (opens the gallery on exactly those items) and **Mark seen**.
- **Hold reasons** in plain words with the fix beside them: "Instagram wants a sign-in → Open sign-in", "X is slowing us down, resumes 14:20", "Site refused (403), parked".
- **One-click origin**: `P` in the viewer or the inspector block; reverse jump from any source or event row to its images.
- When agents add items while the operator is looking, show a "75 new, refresh" pill; never reshuffle under the cursor.

</topic>

<topic id="subject-and-sources" summary="Subject page and source ledger">

## Subject page and source ledger

```
+--------------------------------------------------------------------------+
| [portrait] KARINA  (aespa)  aliases...  born YYYY-MM-DD   [Edit] [Note]  |
| Events 456 | dug deep 212 | images 10,285 | blocked 3 | last run 2h ago  |
+--------------------------------------------------------------------------+
|  Timeline  |  Gallery  |  Sources  |  Notes                              |
+--------------------------------------------------------------------------+
| Source            Family     Status   Last check  Depth    Images  Yield |
| @fansite_a        X fansite  active   2h ago      all      832     high  |
| dcinside gallery  Forum      blocked  1d ago      p.40/??  120     low   |
|   hold: sign-in needed  [Open sign-in]                                   |
| press: dispatch   Press      dug dry  3d ago      all      64      -     |
+--------------------------------------------------------------------------+
```

- Subject list is a master-detail pane. The age-at-capture and date-range filters from the brief live in the Gallery filter bar and in every hand-off dialog.
- Source ledger is a table (list-first fits here) with a detail pane: history, per-event coverage, notes, "show images".
- Coverage matrix toggle: rows = events, columns = source families.

</topic>

<topic id="decomposition" summary="Keeping this out of the 7,319-line page">

## Front-end decomposition

```
src/features/{gallery,calendar,subjects,sources,activity,tags,notes}/
src/ui/      Toolbar SplitPane Drawer Table StatusStrip Chip Meter FocusModal DateField Thumb
src/data/    one typed client per backend command family, one feature feed
```

- Rules: component files ≤ 300 lines; no inline `style`; features import only from `ui/` and `data/`; each feature has one lazy entry and takes `visible`; selection lives in an external store read with `useSyncExternalStore` so one tile re-renders, not the grid. No new state or component library.
- One new `AppPage` with lanes: Inbox · Calendar · Subjects · Sources · Gallery · Activity.
- **The 19 source-text tests** (their contents are NOT_INSPECTED):
  1. Phase 1 adds only new folders; `LibraryPage.tsx` is unchanged, so no test moves.
  2. Phase 2 lifts the contiguous Media Library block (`LibraryPage.tsx:6616-6970`) into a thin page that composes `features/gallery`. Each affected test is classed as behaviour (rewrite against the extracted module with jsdom, already available), text pin (re-point through one `sourceOf(module)` helper), or obsolete (operator-approved removal).
  3. One extraction per commit, test count never drops, plus a ratchet test: `LibraryPage.tsx` may only shrink.

</topic>

<topic id="field-research" summary="What each product or library does well or badly">

## Field notes

| Product | Does well | Does badly / caveat |
|---|---|---|
| Eagle 4 | Tag panel, smart folders, colour/shape filters | Closed; no event or provenance model |
| Hydrus | Namespaced tags, siblings/parents, keyboard archive/delete filter | Own docs: slows above ~40k files per page |
| Immich | Month-bucket timeline, thumbhash + two tiers, scrubber | Server product; justified rows |
| PhotoPrism | Clear size ladder, hash-named thumbnail store | Weak bulk editing |
| Stash (AGPL-3.0) | Performer/studio/tag pages; wall zoom (v0.29); image phash (v0.31) | Paginated lists |
| digiKam 9.1 | Tag hierarchy, light table, survey tool | Heavy UI |
| Lightroom Classic | Grid/Loupe/Compare/Survey, filmstrip | Catalogue complexity |
| TagStudio 9.5 (GPL-3.0) | Aliases, parent tags, categories | Alpha |
| Apple Photos | Years / Months / Days / All Photos | No provenance |
| Google Photos, Adobe Bridge | Scrubber; folder browsing | Not verified this round |

| Library (npm `latest`, checked 2026-12-03) | Licence | Verdict |
|---|---|---|
| FullCalendar 7.1.5 (`@fullcalendar/react`, React 17–19) | Core MIT; timeline/resource views premium (commercial or AGPLv3) | Fallback for month/list only |
| Schedule-X `@schedule-x/calendar` 4.9.2, `/react` 4.1.0 | MIT core; resource view premium, per project | Rejected: Preact + signals inside, lanes paid |
| react-big-calendar 1.20.0 (React 19 ok) | MIT | Rejected: pulls moment, luxon, dayjs, lodash, globalize; no year or lane view |
| vis-timeline 8.5.6 | Apache-2.0 OR MIT | Rejected: imperative, own DOM, moment peer |
| react-calendar-timeline 0.30.0-beta.4 | MIT | Rejected: beta |
| react-day-picker 10.0.2 | MIT | Not needed; native date input kept |
| yet-another-react-lightbox 3.33.1 (React 16.8–19) | MIT | Fallback viewer; Zoom and Thumbnails plugins. Whether every control can carry VV attributes: UNVERIFIED |
| PhotoSwipe 5.4.4 | MIT | Rejected: last release May 2024, not React |
| react-photo-album 3.6.2 | MIT | Rejected for v1: no virtualization claim |
| @tanstack/react-virtual 3.14.31 (VV pins 3.14.22) | MIT | Keep |
| thumbhash (evanw) | MIT; JS and Rust | Use |
| fast_image_resize 6.2.0 (crate) | MIT OR Apache-2.0 | Suggest to backend; CPU SIMD, no GPU |

Shared reason for the in-house calendar and viewer: third-party widgets render their own buttons, which cannot be declared to `/agent/ui_audit` without patching their DOM.

</topic>

<topic id="gaps-qol-failures" summary="Gaps, quality-of-life wins, failure scenarios">

## Gaps in the request

- No "seen / unseen" concept; without it the operator cannot tell new results from old.
- No controlled list of source families; the coverage view depends on it (579 free strings in job 0007).
- Date precision and time zone for events are unstated; Korean events need event-local dates.
- Two event stores (Facial's Obsidian timeline and a new VV one) would give two calendars.
- The manual renders one paragraph per topic; a picture-led chapter (R14) needs a small renderer extension (steps, images).
- VV is light-theme only; pictures are judged better on a dark neutral surface.

## Quality-of-life wins

1. Tile-size slider and Ctrl+wheel, remembered per view. 2. Space for quick look. 3. "New only" toggle. 4. Undo toast instead of confirm dialogs for tags, notes and links. 5. `?` shortcut sheet. 6. Plain labels, technical detail behind "Details", no raw `\\?\` paths in rows. 7. Pinned saved views. 8. Jump to date / event. 9. Dark viewer surface. 10. Bundle the two fonts locally (today fetched from Google Fonts in an offline app).

## Failure scenarios

| Scenario | Mitigation |
|---|---|
| Fast scroll floods thumbnail requests | Thumbhash while scrolling, load after ~120 ms idle, bounded backend pool |
| Media protocol becomes a file-read hole | IDs only, GET only, fixed tier list |
| NAS offline | Thumbnails from local cache; originals show "storage away", no probing while browsing |
| Bulk action on 1 M selected | Backend job with progress, count shown first, undo receipt |
| Audit overflows 1,500 elements | One action per tile |
| Snapshot shows empty tiles | CORS setup in U1; proof checks pixels |
| Operator note lost to an agent write | Separate signed channels |

</topic>

<topic id="questions" summary="Resolved technical questions and operator questions">

## Technical questions resolved

- Asset protocol or custom protocol for tiles? Custom, async, ID-addressed (U1).
- Justified or uniform grid? Uniform (U4).
- Calendar library? None; in-house, FullCalendar MIT core as fallback (U6).
- Lightbox library? In-house; YARL as fallback (U5).
- New nav buttons? One page with lanes.
- GPU? None; all resizing on CPU.

## Questions for the operator

1. **Name.** Candidates: **Scout**, **Dossier**, **Chronicle**, **Sourcing Desk**, **Trove**. Default: Scout (agents "scout" an event; works for a person, a brand or a studio).
2. Should the Media Library open as pictures when you are looking at images (lists stay for videos)? Default: yes.
3. Big viewer on a dark background? Default: yes.
4. New results grouped by event or by agent run? Default: by event.
5. Favourite heart only, or 1–5 stars as well? Default: heart only, plus tags.
6. Show agents' remarks next to your own notes, clearly marked? Default: yes.
7. Calendar dates in the event's local time, with your time on hover? Default: yes; week starts Monday.

</topic>

<topic id="sources" summary="What was read and what was rejected">

## Sources

- Tauri: https://v2.tauri.app/security/asset-protocol/ · https://v2.tauri.app/security/csp/ · https://docs.rs/crate/tauri/2.9.1/source/src/protocol/asset.rs · https://docs.rs/tauri/latest/tauri/struct.Builder.html · https://docs.rs/wry/latest/wry/struct.WebViewBuilder.html
- WebView2: https://learn.microsoft.com/en-us/microsoft-edge/webview2/how-to/webresourcerequested · html2canvas: https://html2canvas.hertzen.com/configuration
- Versions and licences: `registry.npmjs.org/<package>/latest` for every package in the table; crates.io API for fast_image_resize
- Calendars: https://fullcalendar.io/license · https://v7.fullcalendar.io/changelog · https://github.com/schedule-x/schedule-x · https://schedule-x.dev/docs/calendar/views · https://schedule-x.dev/premium
- Libraries: https://docs.immich.app/administration/system-settings/ (250 px WebP / 1440 px JPEG defaults seen only on a release-note mirror) · https://docs.photoprism.app/developer-guide/media/thumbnails/ · https://hydrusnetwork.github.io/hydrus/getting_started_files.html · https://hydrusnetwork.github.io/hydrus/getting_started_more_tags.html · https://pkg.go.dev/github.com/stashapp/stash@v0.31.1 · https://github.com/TagStudioDev/TagStudio · https://eagle.cool/blog/post/eagle4-build6 · https://www.digikam.org/news/2026-06-07-9.1.0_release_announcement/ · https://helpx.adobe.com/lightroom-classic/desktop/introduction-to-lightroom-classic/keyboard-shortcuts.html · https://support.apple.com/guide/photos/pht56eafa987/mac · https://github.com/evanw/thumbhash · https://github.com/igordanchenko/react-photo-album
- VV files opened to confirm UI facts: `product/desktop/src-tauri/tauri.conf.json:26-32`, `product/desktop/src/components/archiver/MediaLibraryPlayback.tsx`, `governance/spec/PRODUCT_SPEC.md:200-204, 672-675`.

Rejected: auto-generated wikis as evidence; base64 or binary IPC for tiles; built-in asset protocol for tiles; justified layout for v1; all premium calendar tiers.

Not verified this round: Eagle licence, Google Photos, Adobe Bridge, Hydrus/Immich/PhotoPrism licences, Stash release notes beyond mirrors, WebView2 caching of custom-scheme replies, `html2canvas` fidelity on image grids in VV, which thread Tauri calls a protocol handler on.

</topic>
