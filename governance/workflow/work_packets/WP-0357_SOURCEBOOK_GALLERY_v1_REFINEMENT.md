---
file_id: wp-0357-sourcebook-gallery-refinement
file_kind: refinement
updated_at: 2026-12-03
---

<topic id="scope" wp="WP-0357">

# Scope

Packet 1 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery table row 1; decision E15). The operator said "the media gallery is in dire need of a revamp/refactor" and "name, date, location and other meta data should be held by vv, and shown in the galery. together with its notes and tags". This packet builds the gallery the later packets fill: a new top-level page `sourcebook` with a Gallery tab over the existing library (pictures and videos), a dark viewer, slideshow and favourites, and the tile cache that makes it fast, in the first workspace crate `voxvulgi_tiles`.

What the packet does:

- A page `sourcebook` between Media Library and Jobs/Queue, Gallery tab only, "?" help (contract A01, A02, A22).
- A grid over `library_collection_snapshot` / `library_query_rows` with All, Pictures, Videos, Favourites and "Find in these pictures", newest first (A03, A04).
- A caption line per tile from what the library knows today (title, source, download date), switchable (A05, A06).
- A viewer with previous/next, slideshow, the metadata block, favourite, and the existing library player for videos with "Open in your player" (A07 to A11).
- Tiles through one async custom scheme `vvtile` into same-origin blob URLs, never base64 over IPC (A12).
- The crate `voxvulgi_tiles` with the budgets of plan Appendix E row "Tiles", a free-space guard and least-recently-used eviction, writing nothing to the database (A13 to A16).
- A cache folder setting like the diagnostics trace folder (A17).
- A "tiles settled" signal that the snapshot path waits for (A18, A19).
- An `InvokeTimer` on `library_thumbnail_data_url` (A20).

Why: spike 4 measured today's thumbnail path at 9.5 s for 30 cold tiles (limit 3 s); spike 3 showed snapshots catch placeholders on a cold cache; the Media Library page (`LibraryPage.tsx`, 7,319 lines) is pinned by 19 text-reading tests and stays as it is until plan Milestone 3 A.

Non-goals (each arrives with its packet, and nothing of it is shown disabled before): person, event, when, where, tag and album filters; who, event and where in captions; notes, tags, hide, albums, selection bar, undo button; New, Calendar and Subjects tabs; the Media Library switch; any engine change; any database table; agent seats; bridge hardening (WP-0358).

Invariants:

- `LibraryPage.tsx` byte-identical; its 19 tests unchanged and passing; the list-first spec line unchanged.
- No database write per tile; no store read before database readiness (VV-STARTUP-001 to 004).
- Hidden proof runs only: no window raised, no operator input, no external program started.
- Version 0.2.1; `BUILD_CHANGELOG.md` unchanged.
- No drive letter or user path in product code (GLOBAL-PORTABILITY).

How it relates to the project: the crate is the first member of the `product/crates/` workspace (VV-0356-TD-001, TD-052); later packets add the kernel, annotation and sourcebook crates beside it, and Milestone 3 A moves the Media Library onto this gallery, reusing `src/shared/`.

</topic>

<topic id="current-state" wp="WP-0357">

# Current state (read 2026-12-03, main at cbcfbb1 plus uncommitted governance files)

## Thumbnails today

- `product/desktop/src-tauri/src/surreal_desktop_commands_library.rs:64-83` `library_thumbnail_data_url`: no `InvokeTimer`; calls `desktop_ensure_thumbnail_path` through `query_store`, reads the file and returns a base64 data URL. `external_media` is true only for `Startup::Installed` (`:72-74`).
- `product/engine/src/surreal_parity_library.rs:451-505` `desktop_ensure_thumbnail_path`: reuses a readable recorded thumbnail, else `cache/thumbs/<item>.jpg`, else runs ffmpeg; `:507-512` `set_library_thumbnail_path` takes `lock_trial_work()` and writes the path to the store (a database write on every first thumbnail).
- `product/engine/src/ffmpeg.rs:200-207` `generate_thumbnail`; `:235-245` arguments `-nostdin -y -ss <t> -i <in> -frames:v 1 -vf scale='min(480,iw)':-2 -q:v 3`; `:78-81` `ISOLATED_IMPORT_INPUT_OPTIONS` whitelists only audio/video demuxers, so isolated imports get no picture thumbnails (WP-0356 hidden_app_setup.md).
- `product/engine/src/cmd.rs:295-301` background commands use `CREATE_NO_WINDOW`.
- `product/engine/src/paths.rs:510-516` `cache_dir()` = `<base>/cache`, `thumbnail_cache_dir()` = `<base>/cache/thumbs`; `:1125-1132` `ffmpeg_cmd()` falls back to PATH `ffmpeg`; `:638-639` the diagnostics trace override file `config/diagnostics_trace_dir.txt`.
- `product/engine/src/library.rs:317-318` today's thumbnail cache: 512 MiB, 45 days; `:446-460` cache path and seek time (10% of duration, at most 5 s); `:107-109` `resolve_media_path`.
- `product/engine/src/surreal_desktop_localization.rs:1001` `localization_profile_file` (isolated profiles read only inside the profile).
- `product/engine/src/surreal_desktop_library.rs:797-803` `desktop_get_library_item` (one read per item).
- Frontend: `product/desktop/src/components/archiver/ThumbnailPreview.tsx:5-22` one `invoke` per tile when it intersects (root margin 80 px); `product/desktop/src/lib/thumbnailRequests.ts:8` two at a time, 64-entry cache. `App.tsx:661-719` `LocalizationThumbnail` also calls `library_thumbnail_data_url`.

## Library queries the gallery reuses

- `product/desktop/src/lib/libraryCollection.ts:13-22` `libraryCollectionReader` (`library_collection_snapshot` with snake-cased options, `library_query_rows` with request and span ids); `:24-43` `createLibraryCollection` (all ids once, pages of at most 1,000 hydrated).
- `product/engine/src/surreal_desktop_library.rs:404-415` options: `media_type` in all, video, image, audio, favorites, other; favorites uses `favorite_item_ids`; `:194-196` and `:333-347` kind from extension, dimensions and codecs; there is no "pictures and videos only" predicate.
- `product/desktop/src-tauri/src/surreal_desktop_mode.rs:190-215` both commands already carry `InvokeTimer` with request and span ids.
- `product/desktop/src/lib/usePagedRows.ts:35` pages of 200 rows by default.
- `product/desktop/src/components/VirtualCollection.tsx:27-88` grid lanes, overscan 5 rows (`:52`), `data-agent-scroll-region`, `data-total-count`, `aria-posinset`.

## Favourites today

- `product/desktop/src/pages/LibraryPage.tsx:1296-1305` favourites read once from the UI preference key `voxvulgi.v1.library.favorites`; `:2906-2911` every LibraryPage instance writes its own in-memory set back with `safeLocalStorageSet` (no compare-and-set); `:1688` the Favorites filter sends `favoriteItemIds`.
- `product/desktop/src/lib/persist.ts:30-37` "localStorage" here is the native UI preference store (`desktop_ui_preferences_set`); `:65-72` `readLocalStorageBaseline` and `verifiedLocalStorageSet` support an expected value.
- `product/desktop/src-tauri/src/ui_preferences.rs:9` 1 MiB per value; `:11` file `config/ui_preferences_v1.json`; `:216-226` compare-and-set.
- `product/desktop/src/lib/uiPreferences.ts:34` the migrated origin is `http://tauri.localhost` (the app's WebView origin).

## Player and openers

- `product/desktop/src/components/archiver/MediaLibraryPlayback.tsx:6-24` the existing library player: `media_asset_allow` then the asset protocol; image, audio or video element; failure line "Preview unavailable. Use Open file to try your external player."
- `product/desktop/src-tauri/src/surreal_desktop_mode.rs:607-640` `media_asset_allow` applies the same installed/isolated rule.
- `product/desktop/src/lib/pathOpener.ts:25-27` `openPathBestEffort` (`shell_open_path`); `LibraryPage.tsx:41,6963` `openUrl` for source pages. Both start external programs.

## Page registration and agent surface

- `product/desktop/src/App.tsx:207-216` `type AppPage`; `:846-861` `parseStoredPage`; `:194-197` lazy page import pattern; `:3379` `visitedPages` (pages stay mounted once visited); `:4065-4153` `contentByPage`; `:4317-4353` right nav group (Image Archive, Media Library, Jobs/Queue, Diagnostics, Options) with `data-agent-action-id="navigation.<page>"`; `:3517-3536` window globals; `:3609-3645` the `agent-snapshot-request` listener; `:105-130` dump; `:156-184` `captureVisualDebuggerCanvas` (html2canvas, no `useCORS`, `imageTimeout: 3_000`), pinned by `tests/freezeContainmentContract.test.ts:632-668`.
- `product/desktop/src-tauri/src/lib.rs:477-487` the valid page list of `/agent/navigate`; `:752-815` `agent_handle_snapshot`: native capture first unless `scroll_top` is given, else the frontend path, re-emitted every 5 s up to 30 s; `:3644-3860` `InvokeTimer`.
- `product/desktop/src/lib/agentUiAudit.ts:260-282` `classifySafeAgentActions` (action id pattern `^[a-z0-9][a-z0-9._-]{2,127}$`; effects read_only, external_probe, reversible_state_change; input kinds text, select); `:301-312` reads `data-agent-action-id`, `data-agent-effect-class`, `data-agent-input-kind`; `:359-371` scroll region and collection position; `class_name` is part of every audited element.
- `product/desktop/src/lib/agentManual.json`: `topics` are `{title, body}` (32 today); `product/desktop/src-tauri/src/agent_control.rs:5` includes the file into the Rust build; `product/desktop/src/components/AgentManual.tsx` renders all topics with a search.

## Tauri setup

- `product/desktop/src-tauri/src/surreal_desktop_mode.rs:2318-2329` the only `tauri::Builder` (plugins, `on_window_event`, `setup`); `:2455` `invoke_handler(main_window_commands(...))`; `:1935-1945` commands only for the webview labelled `main`; `:2221` the store is managed in `publish` after database readiness, `:2285` `Startup` likewise; `:2653-2688` the Exit arm (queue workers stop, then the SurrealDB runtime shuts down); `:2700-2777` and `:2783-2803` source-order tests over `run()` up to `.invoke_handler(` (they count `.fail(` and `exit_failed_hidden_startup(` at 4 each).
- `product/desktop/src-tauri/tauri.conf.json:26-32` `csp: null`; asset protocol enabled with an empty scope.
- `product/desktop/src-tauri/Cargo.toml`: `tauri = "2"` (lock 2.10.2) with `protocol-asset`; `windows-sys` 0.59 with `Win32_Storage_FileSystem`; lock also holds `windows` 0.61.3.
- tauri 2.10.2 `src/app.rs:2049-2064` `register_asynchronous_uri_scheme_protocol(name, Fn(UriSchemeContext, http::Request<Vec<u8>>, UriSchemeResponder))`; `:2040-2047` on Windows the origin is `http://<scheme>.localhost/`; `:2318-2330` `UriSchemeContext::webview_label`. `scripts/core.js:13-19` `convertFileSrc(path, protocol)` returns `http://<protocol>.localhost/<encodeURIComponent(path)>` on Windows.

## Settings pattern

- `product/desktop/src-tauri/src/lib.rs:7299-7336` `diagnostics_trace_dir_set` / `:7339` `_use_default` (create, check, canonicalize, write override, return status).
- `product/desktop/src/pages/OptionsPage.tsx:1621-1650` handlers; `:5029-5040` the "Diagnostics trace" section (Move folder…, Use default folder, Open folder; no agent action ids).
- `product/desktop/src/lib/optionsSettingsRegistry.ts:379` setting `diagnostics.trace-root`; `product/desktop/tests/optionsSettingsRegistry.test.ts:49` pins 6 diagnostics settings; `:389-399` Options is the sole frontend writer of registry command families.

## Build and tests

- `governance/scripts/build_desktop_target.ps1:921-944` sets `CARGO_TARGET_DIR` to `build_target/cargo_cache` and runs `npm run tauri build`; no `-j` option, so `CARGO_BUILD_JOBS=4` is set in the environment.
- `product/desktop/package.json:9` `test:contracts` runs `node --import tsx --test`; jsdom render tests exist (`tests/mediaLibraryToolbar.test.ts`).
- The 19 test files that read `LibraryPage.tsx` as text: `agentUiAuditContract`, `browserCookieSourceContract`, `canonicalDownloadTracksContract`, `causalFreezeDiagnosticsContract`, `cohesiveWorkspacesContract`, `dbStartupContentionContract`, `freezeContainmentContract`, `mediaLibraryCanonicalQueryContract`, `optionsSettingsRegistry`, `providerMetadataContract`, `retryStopRules`, `revealMediaTruthfulnessContract`, `subscriptionLifecycleContract`, `subscriptionVideoLifecycleContract`, `wp0298ProjectionFreshness`, `wp0340SubscriptionProjection`, `wp0341SubscriptionLoading`, `youtubeLibraryTargetContract`, `youtubeSingleHistoryContract` (all `tests/<name>.test.ts`). `optionsSettingsRegistry.test.ts` is one of them and MT-02 changes only its diagnostics count and sole-writer list, not its LibraryPage assertions.

## WP-0356 evidence used

- Spike 3: snapshot fidelity is a load problem, not a capture problem (200/200 once loaded; 153/200 cold).
- Spike 4: 2 parallel ffmpeg runs, about 630 ms each, 30th cold tile at 9,463 ms; warm disk 16/16 after 500 ms.
- Spike 6: the workspace needs `exclude`; lockfiles gained only the local package; a fresh worktree needs the pinned `surreal.exe`.
- `hidden_app_setup.md`: `--agent-headless` cannot create a profile (bootstrap with `--surreal-installed-profile-proof`); window fixed at 800x600; no graceful shutdown route; fixture list and source.

</topic>

<topic id="research" wp="WP-0357">

# Research basis

## Sources checked

- Plan research: `round_1/ui_frontend.md` U1 (custom async scheme by item id and tier, not IPC; Tauri's asset protocol sets no `Cache-Control` and blocks its thread on the file read in tauri 2.9.1 `protocol/asset.rs`; html2canvas and cross-origin images), `round_3/ui_frontend.md` topics `tiles`, `decisions` 3 and 13, `appendix`; plan Appendix A, E, G; packet-0 results.
- Primary code read this round (no network): tauri 2.10.2 `src/app.rs` and `scripts/core.js` from the local cargo registry (API and URL shape verified); the repo files listed under current-state.
- Field patterns carried from the plan's research basis: tiles by id made lazily (Immich, PhotoPrism); grid plus viewer (Lightroom, Eagle, digiKam); content-addressed names in fan-out folders (Git, Hydrus).
- No new external research was run for this contract (constraint: no network). The research claims below that come from the round files are marked as such; nothing new is presented as verified.

## Chosen approach

1. **Transport.** One async custom scheme `vvtile` registered on the builder, URL by tier and item id plus a version `v` (fnv1a32 of the media path), so URLs are immutable and a cache hit needs no store read. The handler returns at once and works on a blocking thread.
2. **Snapshot fidelity.** The page fetches each tile with `fetch` into a same-origin blob URL. html2canvas draws same-origin images without `useCORS`, so `captureVisualDebuggerCanvas` and its pinned test stay unchanged. The handler answers CORS only for `http://tauri.localhost` (needed for `fetch` from the app origin to `http://vvtile.localhost`).
3. **Settled signal.** A small registry of visible tiles; grid attributes, a class read by `ui_audit`, a window function used by the dump, and a wait of at most 3,000 ms in both frontend snapshot paths (below the bridge's 5 s re-emit).
4. **Crate.** No engine type and no third-party dependency: generator behind a trait (ffmpeg shipped; fakes in tests), free space and trace as shell callbacks, std threads for 2 view workers, 1 ahead worker, a maintenance thread for the index and eviction.
5. **Cold speed.** Reuse an item's existing readable 480 px thumbnail by copying it (installed profiles have one from import); for still JPEGs read the header width and decode with ffmpeg `-lowres` when the picture is at least twice 480 px; else plain ffmpeg. A bench test against the fixtures gates MT-03.
6. **Favourites.** Same key as today; compare-and-set through `verifiedLocalStorageSet`; "Saved" after the receipt.
7. **Player.** Reuse `MediaLibraryPlayback` unchanged; the viewer reads its state through capture-phase media events.

## Rejected options

- Base64 data URLs over IPC (today's path): 9.5 s for 30 cold tiles (spike 4), large IPC payloads; rejected by the lead.
- Tauri's asset protocol for tiles: per-file scope grants, no `Cache-Control`, blocking read (round 1, tauri 2.9.1 source; not re-read for 2.10.2: UNVERIFIED for this version).
- `<img src>` pointing at the scheme plus `useCORS: true`: changes the shared snapshot helper for every page (pinned by `freezeContainmentContract.test.ts`), and html2canvas would re-fetch every image; blob URLs need no snapshot change and give the page exact load events for the settled signal.
- Tiles keyed by item id only: a moved or re-imported file would keep a stale tile, and immutable caching would be wrong; the `v` hash costs nothing on the client, which already has `media_path`.
- Reusing `desktop_ensure_thumbnail_path`: writes the store under the write lock on every first thumbnail (`surreal_parity_library.rs:507-512`).
- An in-process JPEG decoder crate (`image`, `zune-jpeg`, `jpeg-decoder`): new registry packages and licences; kept as a later option only if the ffmpeg path and the Windows Imaging Component both fail (open decision 4).
- Tile code inside `lib.rs`: plan E15 loser.
- A sort control, per-kind counts, selection bar: not in the lead's packet-1 list; per-kind counts would need three ID snapshots at 163,000 items.

## UNVERIFIED (to be settled by the named step)

- ffmpeg 8.1.1 honours `-lowres` for JPEG input and it brings a cold tile under about 200 ms per worker (MT-01 bench).
- Which thread wry calls the async scheme handler on (treated as the UI thread; the handler never blocks).
- WebView2 HTTP caching of custom-scheme responses (the client LRU of blob URLs does not depend on it).
- WebView2 plays H.264 in MKV through the asset protocol (round 3 U4; MT-03 P10 records the result; either outcome passes A09).
- First-screen time at 162,896 items through `library_collection_snapshot` (MT-03 P16).
- Free space on C: "about 200 GB" (lead) against "2.3% free" in plan Appendix E (older note); the guard reads the real value.

## Validation plan

Unit tests per microtask (contract `tests_to_add`), the MT-01 bench gate, one integrated test run and the core build (MT-03 S1), then hidden-profile proofs P01 to P16 with raw requests, trace rows, snapshots and file listings in `wp_runs/WP-0357/`.

</topic>

<topic id="red-team" wp="WP-0357">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| Cold tiles still too slow | ffmpeg start plus a 3.5 MB JPEG decode stays near 630 ms per run, so 30 tiles take about 9.5 s with 2 workers | MT-01: copy existing thumbnails, `-lowres` for large JPEGs, ignored bench on the fixtures gated at 3,000 ms before MT-03; on failure stop and escalate (open decision 4), never raise worker counts silently |
| Snapshot shows empty tiles | html2canvas skips cross-origin images from `http://vvtile.localhost` | MT-02: blob URLs from `fetch` (same origin); MT-03 P04 counts pixels per audited tile |
| Snapshot taken before tiles load | An agent snapshots right after navigating and gets placeholders (spike 3) | MT-02: settled signal and a wait of at most 3,000 ms in both frontend snapshot paths; MT-03 P04 snapshots without any agent wait |
| Settled wait collides with the bridge | A wait of 5 s or more makes `agent_handle_snapshot` re-emit, so two captures run at once | MT-02: wait capped at 3,000 ms; test asserts the constant is below 5,000 |
| Native capture ignores the signal | On the visible app `PrintWindow` runs before any frontend wait | MT-03 uses `scroll_top: 0` (frontend path, `lib.rs:781-788`) for proofs; native path unchanged and recorded as open decision 9 |
| Window freezes during scroll | The scheme handler reads files or the store on the callback thread | MT-01: handler moves all work to `spawn_blocking`; MT-03 P06 checks for `freeze_detected` rows |
| Store read before readiness | A tile request during startup reaches the store | MT-01: 503 `not_ready` until store, paths and startup are managed in `publish`; wp0354 startup tests rerun |
| Database write per tile | Tile path calls `desktop_ensure_thumbnail_path` and takes the write lock | MT-01 source test `wp0357_tiles_never_write_store` |
| Disk fills | Cache grows on the app-data volume | MT-01: 5 GB cap, eviction to 4.5 GB, no write below 20 GB free; unit tests with fake free space |
| Eviction deletes operator files | The operator moves the cache folder onto a picture folder | MT-01: delete only names matching the tile pattern inside the two-level layout, never through a reparse point; decoy-file test |
| Another webview reads tiles | The sign-in window, on a third-party site, requests `http://vvtile.localhost/...` | MT-01: only label `main` is served (403 otherwise); CORS only for `http://tauri.localhost`; test |
| Path tricks in the URL | `..%2F` or a long id reaches the file system | MT-01: id pattern `[A-Za-z0-9_-]{1,128}`, the URL never carries a path; parsing test |
| ffmpeg fetches remote data | A crafted media file makes ffmpeg open a URL | MT-01: `-protocol_whitelist file`; isolated profiles read only profile media |
| Console flash or focus theft | ffmpeg starts with a console window in a hidden run | MT-01: `CREATE_NO_WINDOW` in the crate and an argument test; MT-03 P14 checks for windows |
| Favourite lost | A mounted LibraryPage writes its stale set after Sourcebook added a favourite | MT-02: compare-and-set and re-read on show; residual risk recorded (open decision 8); MT-03 P12 reads the preference file |
| Favourites value too large | The set passes the 1 MiB preference limit | MT-02: refuse with a message, state unchanged; test |
| Stale tile | A file is replaced at the same path | Key includes `v` of the path (moves and re-imports change it); same-path replacement remains, recorded |
| Queue floods on fast scroll | Hundreds of requests fill the 256 queue and everything answers busy | MT-02: 120 ms mount delay, abort on unmount, 8 in flight, 503 backoff; ahead only after settled |
| Slow first screen at full size | `library_collection_snapshot` returns 162,896 ids per filter change | Existing path, already timed; MT-03 P16 on a live copy; bucketed reads are a later packet if it fails |
| Pinned tests break | Edits to `App.tsx` break `freezeContainmentContract`, or LibraryPage tests fail | MT-02: wait only in callers, `captureVisualDebuggerCanvas` untouched, LibraryPage untouched; MT-02 and MT-03 run the 19 files plus the pinned ones |
| Startup-order tests break | The builder line adds a counted token or a background start to `run()` | MT-01: one builder line naming `sourcebook_tiles::handle`; wp0354 tests rerun |
| Workspace breaks builds | cargo in engine or src-tauri walks up to `product/Cargo.toml` | MT-01: `exclude` of the three crates (spike 6); src-tauri tests and the core build prove it |
| Lockfile drift | A third-party dependency adds registry packages | MT-01: zero third-party dependencies; lock diff check |
| Workers alive at exit | A tile worker reads the store after the SurrealDB server stopped | MT-01: `shutdown` joins workers and kills ffmpeg in the Exit arm before the runtime shutdown; source-order test |
| Proof touches operator data | A proof writes to app data or under the old job | MT-03: base dir on D:, copy-only fixtures, source listing before and after, P14 |
| External program in a hidden run | An agent activates "Open in your player" or the page link | MT-02: those two controls have no action id, so `ui_action` refuses them; MT-03 never clicks them |
| Version drift | A build writes a version | MT-03: `-ExpectedVersion 0.2.1`, hashes before and after |
| Compile collisions | Another agent's cargo runs at the same time | MT-01 and MT-03: check for foreign cargo, rustc or link and wait; `-j 4`; warm cache |
| Cache folder missing | The chosen folder is on a disk that is offline | MT-01: serve tiles uncached and show "Missing" in status; no startup dependency |
| Name policy | Tile names carry a library item id, not a scrape id | Item ids are opaque UUIDs with no person, event, date or place; open decision 3 |

</topic>

<topic id="open-decisions" wp="WP-0357">

# Open decisions (defaults used by the contract until the lead or operator says otherwise)

1. **"All" includes audio and other items.** The engine has no pictures-and-videos predicate (`surreal_desktop_library.rs:404`), and packet 1 changes no engine file. Default: All shows what the Media Library's All shows; audio and other items get a "No preview" tile with their kind word. Alternative: an engine predicate (engine edit) in a later packet.
2. **Default cache folder.** Lead decision 6 puts it in the app-data cache folder; VV-0356-POLICY-041 and VV-0356-TD-051 say the data disk. Default: app data, with the guard and the "Move folder…" setting; MT-03 S0 adds a VV-0357 rule that names the amendment.
3. **Tile file names.** `<item id>.t480.<v>.jpg`. VV-0356-POLICY-004 reads "only a scrape id"; videos and library items have none. Default: the opaque library item id (no person, event, date or place, as O3 intends). Alternative: a hash of the item id.
4. **If the cold bench fails.** Options: the Windows Imaging Component in the crate for still pictures (the `windows` 0.61.3 crate is already in src-tauri's lock; its imaging feature adds no package, UNVERIFIED for the workspace lock), or a third view worker (changes the Appendix E budget). Needs the lead's choice; MT-01 stops at the gate.
5. **Scale proof P16.** It needs the operator's VoxVulgi closed to copy the live store. Default: MT-03 asks the lead for a window; until it runs, A27 stays open and the packet stays IN_PROGRESS.
6. **"Find in these pictures".** The existing `query` predicate also matches path, source URL, uploader, codec, provider id and tag, not only titles. Default: use it as is in the current view.
7. **Where the cache setting lives.** Default: Options > Diagnostics next to the trace folder (registry count 6 to 7). Alternative: a Sourcebook module in Options when packet 3 adds more folders.
8. **Favourite clobber.** A Media Library page already mounted keeps its own copy and may write it back after a Sourcebook change (an existing race between LibraryPage instances). Default: accept until Milestone 3 A moves favourites into the store; recorded in the manual topic.
9. **Native snapshot path.** On the visible installed app `/agent/snapshot` without `scroll_top` captures natively without waiting for tiles. Default: unchanged in this packet; bridge work belongs to WP-0358.
10. **Size slider.** The mock-up has it; the lead's list does not name it. Default: included (100 to 320 px), since it is the agreed look and costs one preference.
11. **Undo.** The mock-up shows Undo; packet 1's only change is the favourite, whose button is its own undo. Default: no Undo button in packet 1.
12. **Spec rules before code.** Default: MT-03 step S0 writes the VV-0357 rules before MT-01 and MT-02 start, as repo policy asks for governance before runtime changes.

</topic>
