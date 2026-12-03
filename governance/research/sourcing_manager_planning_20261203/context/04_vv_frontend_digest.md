---
file_id: sourcing-manager-planning-20261203-context-04-vv-frontend-digest
file_kind: research_digest
updated_at: 2026-12-03
scope: read-only inspection of product/desktop/src plus build_rules.md, PRODUCT_SPEC.md and six snapshots
authority: none (context only; code and governance files are canonical)
paths_relative_to: repo root; `src/` means `product/desktop/src/`
---

<topic id="frontend-structure" summary="Framework, page model, state, styling, file sizes">

**Stack** (`product/desktop/package.json`): React ^19.1, react-dom ^19.1, TypeScript ~5.8.3, Vite ^7, Tauri 2 (`@tauri-apps/api`, `plugin-dialog`, `plugin-opener`), `@tanstack/react-virtual` 3.14.22, `html2canvas` ^1.4.1. No router, no state library, no component library, no CSS framework, no icon set, no date/calendar library. Tests: `node --test` + tsx, 91 files in `product/desktop/tests` (jsdom + `@testing-library/react` available).

**Page model**: one `App` component holds `page` in `useState`. `AppPage` union at `src/App.tsx:207-216` has nine values: `localization, video_ingest, instagram_archive, tiktok_archive, image_archive, media_library, jobs, diagnostics, options` (`tiktok_archive` is missing from the CLAUDE.md list but is real). `parseStoredPage` (`App.tsx:846-861`) restores the last page. Pages are lazy imports (`App.tsx:186-205`), mapped in `contentByPage` (`App.tsx:4112-4150`). A visited page stays mounted and is hidden with the `hidden` attribute (`App.tsx:4455-4466`). Navigation is two button groups around a central "glass screen" (`App.tsx:4283-4354`).

**One component serves five pages**: `LibraryPage` (`src/pages/LibraryPage.tsx:955-7319`, a single function) is mounted separately with `mode` = `video_ingest | instagram_archive | tiktok_archive | image_archive | media_library` (`App.tsx:4112-4147`; mode flags at `LibraryPage.tsx:969-973`). So up to five live instances of a 7,319-line component.

**State**: local hooks only. `LibraryPage` has 148 `useState`, 56 `useEffect`, 199 inline `style={{…}}` blocks. Data comes from Tauri `invoke` commands plus polling (`src/lib/activity.ts`). "localStorage" helpers are really durable native UI preferences (`src/lib/persist.ts:30-37` → `desktop_ui_preferences_*`), keys `voxvulgi.v1.*`.

**Styling**: global `src/App.css` (3,477 lines) + 13 small CSS files. Tokens in `:root` (`App.css:3-31`): silver/grey "iTunes metallic" palette, light theme only, base font `19px × --font-scale`. Fonts Agdasima and Baumans are fetched from Google Fonts by URL (`App.css:1`), a network dependency in an offline-installed app. `.card` class still exists (`App.css:1002`, `2725`).

**Size**: 51,299 lines across 111 `.tsx/.ts/.css` files in `src/`. Seven files hold 41,173 lines (80%).

| # | File (under `src/`) | Lines |
|---|---|---|
| 1 | pages/SubtitleEditorPage.tsx | 12054 |
| 2 | pages/LibraryPage.tsx | 7319 |
| 3 | pages/DiagnosticsPage.tsx | 5410 |
| 4 | pages/OptionsPage.tsx | 5065 |
| 5 | App.tsx | 4601 |
| 6 | App.css | 3477 |
| 7 | pages/JobsPage.tsx | 3247 |
| 8 | lib/optionsSettingsRegistry.ts | 679 |
| 9 | lib/agentUiAudit.ts | 565 |
| 10 | lib/archiverRuntime.ts | 543 |
| 11 | lib/diagnosticsDemandCoordinator.ts | 479 |
| 12 | lib/failureStates.ts | 407 |
| 13 | components/archiver/SubscriptionMedia.tsx | 308 |
| 14 | lib/cloneUx.ts | 267 |
| 15 | lib/freezeDetector.ts | 241 |
| 16 | lib/diagnosticsTrace.ts | 231 |
| 17 | components/archiver/ImageSubscriptions.tsx | 229 |
| 18 | components/RootRebindControl.tsx | 228 |
| 19 | lib/localizationRuntime.ts | 219 |
| 20 | lib/sharedDownloadDir.ts | 212 |
| 21 | lib/downloadActivity.ts | 196 |
| 22 | lib/freezeDetector.worker.ts | 195 |
| 23 | lib/fontScale.ts | 190 |
| 24 | components/LocalizationHelp.tsx | 161 |
| 25 | lib/usePagedRows.ts | 155 |
| 26 | components/FailureExplainer.tsx | 153 |
| 27 | lib/collectionScrollAdapter.ts | 152 |
| 28 | components/archiver/SubscriptionBrowser.tsx | 145 |
| 29 | lib/uiPreferences.ts | 137 |
| 30 | components/archiver/MediaLibraryInspector.tsx | 132 |

</topic>

<topic id="media-library-today" summary="Files, component tree, loading, thumbnails, filters, selection, detail view">

**Files**: JSX at `LibraryPage.tsx:6616-6970`; state at `1256-1402`; query wiring at `1671-1736`. Helpers under `src/components/archiver/`: `MediaLibraryTools.tsx` (toolbar, 77), `MediaLibraryRow.tsx` (list row, 55), `MediaLibraryInspector.tsx` (side panel, 132), `MediaLibraryPlayback.tsx` (24), `MediaLibraryItemActivity.tsx` (26), `MediaLibrarySavedViews.tsx` (131), `ThumbnailPreview.tsx` (26), `libraryTypes.ts`, `MediaCollections.css`, `MediaLibraryInspector.css`. Shared: `src/components/VirtualCollection.tsx` (88), `src/lib/usePagedRows.ts`, `libraryCollection.ts`, `collectionScrollAdapter.ts`, `thumbnailRequests.ts`, `useCollectionColumns.ts`.

**Tree**: `h1` → `MediaLibraryTools` (category buttons All/Videos/Images/Audio/Favorites; search; Sort; View; "Select items"; Import; Saved views; `<details>` Filters) → `MediaLibraryResultStatus` → optional selection toolbar → `VirtualCollection` rendering `MediaLibraryRow` (list) or an inline tile (grid) → optional `MediaLibraryInspector` side panel.

**Loading** (no manual pages, virtualized continuous scroll):
1. `library_collection_snapshot` returns the ID of every matching item in one call (`libraryCollection.ts:16-27`; it throws unless `item_ids.length === filtered_total`). With grouping on it also returns a descriptor per item and grouping/sorting is done in JS (`LibraryPage.tsx:1708-1728`). The backend allows one library projection at a time app-wide (`src-tauri/src/surreal_desktop_mode.rs:201-217`).
2. `usePagedRows` hydrates visible rows 200 at a time via `library_query_rows`, one request in flight, max 8 cached pages (`usePagedRows.ts:49-74`; backend cap 200 IDs, `surreal_desktop_mode.rs:185-187`).
3. `VirtualCollection` uses TanStack virtual with overscan 5 and a custom scroll adapter for very tall lists (`VirtualCollection.tsx:44-55`).
All filters, search (250 ms debounce, `LibraryPage.tsx:1675-1679`) and sort are applied by the backend to the full set (`1680-1698`).

**Thumbnails**: one `invoke("library_thumbnail_data_url")` per tile; the backend reads the file and returns a base64 data URL over IPC (`src-tauri/src/surreal_desktop_commands_library.rs:66-83`). Front-end queue: 2 concurrent, 64-entry cache (`thumbnailRequests.ts:8`). A tile clears its image when it leaves the viewport (`ThumbnailPreview.tsx:18-22`). One size only; `alt` is always "Thumbnail" (`:24`).

**Views**: default is List (`LibraryPage.tsx:1285-1288`). List rows show checkbox, star, title, path, duration, source, date added, status, Open (`MediaLibraryRow.tsx:41-54`); a list row has no thumbnail. Grid tile: 178×100 px thumbnail cropped with `cover`, two-line title, one meta line (`LibraryPage.tsx:6932-6951`), fixed 200 px tile height (`MediaCollections.css:50-57`), column minimum 290 px (`LibraryPage.tsx:960`).

**Filters/sort/search**: source (YouTube/Instagram/TikTok/Local), subscription, file availability, added-from/through (two native `<input type="date">`, `LibraryPage.tsx:6689-6690`), file status, "Single videos", "Other media", group by container/folder (`6666-6838`). Sort: date added or title only (`6641-6652`). Saved views: up to 20 named filter sets in a preference (`MediaLibrarySavedViews.tsx:4,58`). Search matches title, path, source URL, codec, provider ID, uploader, subscription title, tag (`libraryTypes.ts:25`).

**Selection and bulk actions**: per-item checkbox; "Select all N matches" (all IDs, `LibraryPage.tsx:2536-2551`); "Select loaded"; Clear. Bulk actions: delete files (Recycle Bin or permanent) and redownload deleted YouTube videos (`6847-6908`). Nothing else.

**Detail view**: side panel taking 32% width (`MediaCollections.css:29`), 320×180 thumbnail or inline `<img>/<video>/<audio>` capped at 280 px height (`MediaLibraryInspector.css:71`), buttons Open file / Preview file / Reveal file / View source / Open in Localization Studio, two disclosures "File and format" and "Source and history" with recent jobs (`MediaLibraryInspector.tsx:94-131`). "Open" hands the file to the external OS app. There is no lightbox, full-screen view, zoom, or next/previous.

**Image vs video**: kind is inferred per item (`LibraryPage.tsx:183`); both use the same row and tile. Images show an empty duration and a 16:9 crop; dimensions appear only inside the inspector disclosure.

**Favorites**: a JSON array of item IDs in preference `voxvulgi.v1.library.favorites` (`LibraryPage.tsx:1296-1305`), not a library record. The Favorites filter sends the whole ID array to the backend on each query (`:1688`).

</topic>

<topic id="media-library-problems" summary="Why it feels bad and what is structurally wrong">

**Why a visual-first user would dislike it**
- It is a file list, not a gallery. Default view is text rows without pictures; the grid shows small 178×100 crops inside 290 px-wide cells, so most of the screen is grey space and portrait images lose their top and bottom.
- Pictures arrive slowly and flicker: two at a time, each a base64 round-trip; scrolling back reloads them once more than 64 have been seen.
- No way to look at an image large, flip to the next, or compare. Preview is a 280 px strip in a side panel that also shrinks the grid.
- Scroll-inside-scroll: the page (`.content`, `App.css:965-973`) scrolls and the result list scrolls separately at `min(72vh, 960px)` (`LibraryPage.tsx:965`). Header, nav and banners take the upper part of the window first (see snapshots).
- Controls are technical ("File availability: Storage unreachable when checked", "Group by Container / folder", "Singles: Top/Bottom/Mixed") and hidden in a disclosure. No tags, people, ratings, notes, or "date published" to browse by.
- Bulk actions are only delete/redownload; no shift-range select, no drag select, no bulk favorite/tag/move.

**Structural problems**
- `LibraryPage` is one 6,365-line function for five pages. Media Library, TikTok saved media and Instagram gallery share the same state (`mediaLibrarySelectedIds`, `mediaFavorites`, `collectionRows`; `LibraryPage.tsx:6616`, `6269-6344`) and branch on `showMediaLibrary` inline (duplicate filter controls at `6763-6806`).
- Any state change (checkbox, star, a page of rows arriving → `setItems`, `:1735`) re-renders the whole component; rows are not memoized.
- At least four separate "show media" implementations: library list, library grid tile, Instagram gallery `<article>` (inline styles, inside `.card`, `6213`, `6272-6336`), "Recent Instagram media" card (`5838+`), plus `SubscriptionMedia.tsx` rows.
- The inspector stores a copy of the item object (`:1316`), so it can go stale after refresh.
- Full ID list per query and a single app-wide projection permit: a second large gallery (sourcing results) would queue behind the library. Behaviour above tens of thousands of items: NOT_INSPECTED (no runtime measurement).
- Accessibility: virtual list exposes `role="list"`/`listitem` with position (`VirtualCollection.tsx`), but list rows use `role="row"`/`cell` with no table/grid parent and the column headings are `aria-hidden` (`LibraryPage.tsx:6912`). No arrow-key navigation between items. Escape closes the inspector (`MediaLibraryInspector.tsx:88-92`). Thumbnails have no meaningful alt text.
- Refactor hazard: 19 test files read `LibraryPage.tsx` as source text (e.g. `tests/mediaLibraryCanonicalQueryContract.test.ts`), so moving code out of that file breaks tests that must be rewritten with it.
- Governance hazard: `governance/spec/PRODUCT_SPEC.md:674` says the Media Library is "list-first with an optional bounded grid view". A gallery-first revamp contradicts current spec text and needs a spec change first.

</topic>

<topic id="image-and-instagram-pages" summary="What Image Archive and Instagram Archiver offer today">

**Image Archive** (`mode="image_archive"`): `Singles | Subscriptions` lane tabs (`LibraryPage.tsx:4656`).
- Singles: "Collect images" — paste page URLs, queue a crawl; advanced options for max pages, wait, follow linked posts, other websites, skip keywords, a pasted sign-in cookie field (`6475-6613`). With Advanced mode on, this is replaced by a "Pinterest archive crawler" (`6423-6473`).
- Subscriptions: `ImageSubscriptions.tsx` — add/edit form for a recurring web page or Pinterest board (interval, page limit, delay, folder, cross-domain, skip keywords) and a virtualized table of sources with Select / Source / Status / Last saved / Actions (Restart-Stop, Check now, Edit, Archive source) (`ImageSubscriptions.tsx:178-228`).
- The page shows no images at all: no results gallery, no per-source thumbnails, no provenance view. Results are only reachable through Media Library → Images. Whether crawled images get thumbnails and source-page provenance in the library record: NOT_INSPECTED (backend).

**Instagram Archiver**: `Singles | Subscriptions | Browse saved media` (`LibraryPage.tsx:4652`).
- Singles: paste links; "Recent Instagram media" shows the latest 10 items as uncropped thumbnails (`5838+`, `1668`).
- Subscriptions: virtualized profile list with detail and a `SubscriptionMedia` list per profile (`6055-6194`).
- Browse: "Instagram Gallery" — profile dropdown, "★ Favorites only", search, count; a virtualized grid of bordered tiles (240 px min column, 200×180 `contain` thumbnail on black, title, path, Open / Folder buttons, star overlay) and a selection bar with delete (`6211-6345`). This is the closest thing to a gallery in the app, and it is card-based.

</topic>

<topic id="existing-organising-ui" summary="Tags, notes, ratings, collections, people, calendar, date pickers">

- **Tags**: no tag UI. Only a backend search-match reason `"tag"` shown as "Matched tag" (`libraryTypes.ts:25`, `MediaLibraryRow.tsx:26`). No tag chips, editor, or filter.
- **Notes**: none on media (`notes` fields exist only on non-media types).
- **Ratings**: none. Only the binary star favorite.
- **Collections**: none user-defined. Related pieces: saved views; "Group by container/folder"; YouTube subscription groups (`youtube_subscription_groups_*` commands used at `LibraryPage.tsx:1996`); multiple "video libraries" (`video_libraries_*`).
- **People / artists / brands**: none. The nearest concept is a subscription (channel/profile/source).
- **Calendar / timeline**: none anywhere in `src/` (grep for `calendar|timeline` returns nothing in UI code).
- **Date pickers**: exactly two native `<input type="date">` (`LibraryPage.tsx:6689-6690`).
- Spec intent not yet built: item detail "tags + notes" (`PRODUCT_SPEC.md:475-479`), "collections/playlists" (`:199`), Smart tags (`:221`, `:421`).

</topic>

<topic id="ui-rules" summary="build_rules.md and UI-relevant PRODUCT_SPEC rules">

**`build_rules.md` (read fully, 72 lines)**
- Every build or UI change is tested through the real app boundary, with visual inspection plus navigation/interaction evidence (`:9-10`).
- Verification must not pop up the window, steal focus, or use the operator's keyboard/mouse (`:11`); computer-use and foreground automation are not acceptable routine paths [VV-BUILD-AGENT-001].
- Every operator workflow needed for proof must be operable through the semantic agent surface, same product behaviour, no test-only path [VV-BUILD-AGENT-002].
- Agent-operable controls need stable semantic identity and must declare permitted action, effect class and availability; generic selectors and arbitrary scripts are forbidden [VV-BUILD-AGENT-003].
- Agent actions are bounded, attributable, return a receipt; long actions stay observable while health/state/audit/navigation/capture stay responsive [VV-BUILD-AGENT-004].
- Destructive or credential-revealing behaviour is not made agent-operable just for coverage [VV-BUILD-AGENT-005]. Audit/action routes need the per-process bridge token [VV-BUILD-AGENT-006].
- Prefer bridge routes `health/state/navigate/snapshot/dump` and the `window.__voxVulgi*` globals; a missing or broken headless route means the build is not verified (`:18-25`).
- **No More Cards** (`:65-71`): no new card-based UI; no generic bordered boxes as the default section separator; use header strips, stepper rows, master-detail panes, tables, lists, toolbars, drawers, accordions, status strips, focused modals; reduce cards when touching card-heavy surfaces; a workflow screen must make current item, active step, next action and end state obvious.

**`PRODUCT_SPEC.md` (grep-read)**
- `:80` lanes Singles/Subscriptions, paste input before filters, compact lists/toolbars not cards. `:83` search covers the full canonical set; select-all covers the full predicate. `:86` acquired images belong to the canonical library and source-membership store.
- `:89` keep the "iTunes reference finish" (metallic silver, glossy buttons). `:90` header layout with central glass screen.
- `:91` lists are continuous scroll with no page or load-more gates; previews bounded to the visible neighbourhood; never trigger a full NAS scan or generate every thumbnail.
- `:187-188` thumbnails on disk, lazy-loaded; list/grid virtualized.
- `:669-675` Media Library is the single canonical library across all sources; tabs All/Videos/Images/Audio/Favorites; favorites are metadata keyed by item ID that survive missing/deleted media; list-first with optional bounded grid; detail drawer; saved views; browsing does not probe storage.

</topic>

<topic id="agent-operability" summary="How UI declares itself to /agent/ui_audit and /agent/ui_action; new-page checklist">

**Contract** (`src/lib/agentUiAudit.ts`)
- Audit inventories `h1,h2,h3,nav,form,section,table,details,summary,button,a[href],input,select,textarea,[role],[data-testid]` (`:397-417`), default limit 700, max 1500 (`:395-396`). `h4`/`h5` are not inventoried unless they carry a role or test ID (the inspector title is an `h4`).
- `data-agent-action-id` — stable product action ID matching `^[a-z0-9][a-z0-9._-]{2,127}$`; with `data-agent-effect-class` ∈ `read_only | external_probe | reversible_state_change` it enables `activate_product_action` (`:273-280`). Per-item IDs embed the record ID, e.g. `library.item.inspect.<id>`.
- `data-agent-input-kind="select"` on a `<select>` → `select_option` (choices listed, max 100); `="text"` on input/textarea → `set_value` (max 2,048 chars). Inputs whose id/name/label/placeholder contain cookie/token/password/secret/credential are refused (`:254-258`).
- Plain `click` is allowed only for `<summary>`, `role="tab"`, elements with `aria-pressed`/`aria-expanded`, or `data-agent-safe-action="true"` (`:272`, `:375-378`).
- Scroll containers: `data-agent-scroll-region="true"` plus `data-total-count`/`data-rendered-count` → `scroll_surface`; items expose `aria-posinset`/`aria-setsize` and `data-collection-key`. `VirtualCollection` already does all of this.
- There is no effect class for destructive actions: destructive buttons carry no action ID (e.g. "Archive selected sources", `ImageSubscriptions.tsx:209`), or open an in-window question first (`library.ask-delete`, `LibraryPage.tsx:6886`).
- Accessible names come from `aria-label`, `aria-labelledby`, `<label>`, placeholder, text, title; unnamed controls are counted in `missing_accessible_name_count`.

**What a new page must do**
1. Add the page ID to `AppPage` (`App.tsx:207`), `parseStoredPage` (`:846`), `contentByPage` (`:4112`), and a nav button with `data-agent-action-id="navigation.<page>"` + `data-agent-effect-class="read_only"` (`:4283-4353`).
2. Add it to the bridge's valid list in `src-tauri/src/lib.rs:477-487`, otherwise `POST /agent/navigate` returns 400. `window.__voxVulgiNavigate` calls `switchPage` directly with no validation (`App.tsx:3534-3536`).
3. Accept a `visible` prop and gate loading/polling on it, because pages stay mounted when hidden.
4. Give every control a label, an action ID and an effect class; use `VirtualCollection` for long lists; give stable `id`s to sections so `navigate` with `section_id` can scroll to them (`App.tsx:3600-3606`).
5. Snapshots are `html2canvas` re-renders of the DOM, saved through `admin_save_snapshot` (`App.tsx:3517-3531`); the bridge snapshot can pre-scroll only `.content` (`:3609-3630`), so inner scrollers need a `scroll_surface` action first. How faithfully `html2canvas` reproduces image grids, video frames or newer CSS: NOT_INSPECTED.
6. Update CLAUDE.md/AGENTS.md endpoint table and the manual (next topic).

Current declaration counts (`data-agent-action-id` or `safe-action`): LibraryPage 69, OptionsPage 23, App 18, DiagnosticsPage 13, JobsPage 4, SubtitleEditorPage 4.

</topic>

<topic id="built-in-manual" summary="Where Options → User manual content lives and how to add a chapter">

- Content: `src/lib/agentManual.json` (127 KB; keys `schema_version`, `title`, `commands` [61], `endpoints` [17], `topics` [32]). Each topic is `{ "title", "body" }` with a plain-text body.
- Renderer: `src/components/AgentManual.tsx` (22 lines) — search box, each topic as `<h3>` + one `<p>`, then an endpoint table and a collapsible list of backend commands with JSON schemas.
- Mount: Options module `manual` (`src/lib/optionsSettingsRegistry.ts:187`), rendered at `src/pages/OptionsPage.tsx:3901`; opened headlessly by navigating to `options` with `section_id: "options-manual"` (`App.tsx:3595-3598`).
- The same JSON is compiled into the backend (`src-tauri/src/agent_control.rs:5`) and served at `GET /agent/manual`; `tests/agentManual.test.ts` checks its command schemas.
- **Adding a chapter** = append one `{title, body}` object to `topics`. Limits today: no images, no headings, no lists, no links, no step-by-step layout — one paragraph of text per topic, and the page is dominated by agent/API material. A visual, non-technical chapter needs a renderer extension.
- A separate `<details className="options-manual" data-testid="options-built-in-manual">` exists at `OptionsPage.tsx:3885`: NOT_INSPECTED.

</topic>

<topic id="snapshots-viewed" summary="What six recent snapshots actually show">

Files viewed (all under `governance/snapshots/`, all 786×594 px headless captures):
1. `WP-0354-RC6/rc6_media_library_1795767528558.png`
2. `WP-0354-RC4/gate_a2_media_library_1795683470404.png`
3. `WP-0354-RC4/gb_media_library_after_70s_1795682858833.png`
4. `WP-0354-RC4/gate_a2_image_archive_1795683464200.png`
5. `WP-0354-RC4/gate_a2_instagram_archive_1795683457885.png`
6. `WP-0354/k_after_restart_image_1795642775553.png`

Observations:
- Header chrome (brand, two nav button blocks, empty cream "glass screen", window buttons) fills roughly the top 40% of the window. In 1 and 3 a "Safe Mode is ON" panel takes another ~30%, leaving only the "MEDIA LIBRARY" title and category buttons visible.
- Media Library (2): title, category buttons, full-width search, one row of Sort / View / Select items / Import file / Refresh / Saved views, a "Filters" disclosure, "0 matching items", an empty-state line. Small stray labels ("1.", "Import options", "2.") sit between buttons.
- Image Archive (4): lane tabs, a "Save images from: Web pages" selector, "Collect images", help text containing a long raw `\\?\D:\…` path, a textarea. No imagery.
- Image Archive subscriptions (6): selection bar in a bordered rounded box; table Select/Source/Status/Last saved/Actions; one row with red multi-line stop text and a vertical stack of Restart / Check now / Edit buttons.
- Instagram (5): lane tabs plus a right-aligned "Browse saved media" button, heading, help paragraph, textarea.
- Page titles use the stylised panel font in 1-3 and a plain sans in 4-6.
- No snapshot of a populated Media Library list, grid, inspector or Instagram gallery was found (`WP-0354*`, `WP-0355*` names checked). Populated gallery appearance is NOT_INSPECTED visually; descriptions above come from code.

</topic>

<topic id="planning-implications" summary="Constraints and reuse points for the revamp and the sourcing manager">

Non-authoritative reading of the evidence above.

- **Reusable**: `VirtualCollection` + `usePagedRows` + `libraryCollection`, `ThumbnailPreview`, the inspector pattern, saved views, `ArchiverLaneTabs`, `SubscriptionEntry`/`SubscriptionTools`, `InWindowQuestion`, the preference store, the `data-agent-*` contract.
- **Built new**: tag chips/editor/filter, notes, subject records, calendar/timeline, date-range picker, lightbox with next/previous, aspect-aware image layout, sized thumbnails, provenance display, range selection, bulk tag/assign.
- **Thumbnail delivery is the gallery bottleneck** (base64 IPC, 2 at a time, cache 64). The asset-protocol path already used for playback (`MediaLibraryPlayback.tsx:10-11`) is a candidate; `PRODUCT_SPEC.md:91` still bounds thumbnail generation.
- **Do not add modes to `LibraryPage`**; extracting the Media Library collides with 19 source-text tests.
- **Spec first**: `PRODUCT_SPEC.md:674` (list-first) must change before a gallery-first library; favorites/tags/notes belong in the library store to meet `:671`.
- **Navigation is full**: nine top-level buttons already wrap to 2-3 rows per side at 786 px; subjects/calendar/sources/results fit better as lanes inside one page.

</topic>
