# VoxVulgi — Product Spec (Rebuild; Cross-Platform; Local-First)

## Sign-in through the in-app sign-in window only (WP-0355)

Operator decision 2026-11-27: "unless pasting cookies still work, lets remove all the other ways to log in.", then "only log in through the pop up from now on" ("the pop up" is the in-app sign-in window). Design: `TECHNICAL_DESIGN.md` VV-0355-TD-008 to VV-0355-TD-026.

- [VV-0355-POLICY-001] The in-app sign-in window is the only way to sign in to YouTube, Instagram and TikTok. It opens from Options → Video Archiver / Instagram Archiver / TikTok Archiver → "Sign in to <service>". VoxVulgi never stores or types a password.
- [VV-0355-POLICY-002] Each service has one saved session (one account), used by every single download, batch and subscription of that service.
- [VV-0355-POLICY-003] Browser sign-in, browser choices, pasted cookies, imported cookie or session files, the Chrome connector, per-subscription sign-ins and per-job sign-ins are not offered for YouTube, Instagram or TikTok. Image Archiver keeps its own request cookie.
- [VV-0355-POLICY-004] A browser, subscription sign-in or job cookie saved by an earlier version is ignored, not deleted. Work that relied on one waits for the saved session and tells the operator to sign in in Options.
- [VV-0355-POLICY-005] Options shows one sign-in section per service: a status (Signed in, Signed in, not tested, Test did not finish, Sign in again, Not signed in), one action row (Sign in / Sign in again, Test sign-in for YouTube and Instagram, Sign out; Save sign-in, Show sign-in window and Cancel while the window is open) and collapsed technical detail. The archiver pages show no sign-in controls. (2026-11-28: TikTok has Test sign-in too, VV-0355-POLICY-012.)
- [VV-0355-POLICY-006] "Sign in again" means YouTube or Instagram itself refused the saved session, or the saved TikTok session expired; a YouTube or Instagram test that could not finish shows "Test did not finish".
- [VV-0355-POLICY-007] Sign-in pop-ups of the service's page (for example "Continue with Google") open in the same private session as the sign-in window and close with it. UNVERIFIED: whether Google accepts its sign-in there. TikTok's "Use QR code" sign-in is the in-window alternative. (2026-11-28, VV-0355-POLICY-008: Google's sign-in worked in TikTok's pop-up on the operator's PC.)
- [VV-0355-POLICY-008] Google's sign-in works in the sign-in window's pop-ups: TikTok's "Continue with Google" pop-up signed in on the operator's PC (2026-11-27).
- [VV-0355-POLICY-009] The YouTube "Test sign-in" passes only for a session that YouTube treats as an account. A saved session without YouTube account cookies, or one YouTube drops during the test, shows "Sign in again".
- [VV-0355-POLICY-010] While the YouTube test runs, its status names the step it waits for (getting ready, starting the YouTube helper, checking the helper's files, waiting for YouTube's answer) and the seconds it has run.
- [VV-0355-POLICY-011] When a YouTube sign-in is saved, VoxVulgi starts the YouTube helper after its startup check, so the first YouTube test or download does not wait for it.
- [VV-0355-POLICY-012] TikTok has "Test sign-in" like YouTube and Instagram; it asks TikTok whether the saved sign-in is signed in, runs after each TikTok sign-in, and its result stays with that sign-in.
- [VV-0355-POLICY-013] The Instagram sign-in test says "Sign in again" only when Instagram answers that the saved sign-in is not signed in, and "Test did not finish" when Instagram is rate-limiting or unreachable; its detail names the reason without the account name.

## YouTube source admission (WP-0344)

- [VV-0344-POLICY-001] Adding a YouTube channel or playlist reports an already-known canonical source and skips saving or indexing it again. Preserve the existing subscription, settings, lifecycle, and jobs.
- [VV-0344-POLICY-002] Index a newly saved source through its recurring track and canonical saved, active, and excluded media checks. Use playlist IDs and verified channel identity; never merge unrelated sources by title or URL resemblance.

## Automatic archive retries (WP-0343)

- [VV-0343-POLICY-001] Automatically retry a recoverable per-media failure in Video, Image, Instagram or TikTok Archiver after the exact original media is positively verified. Apply this to singles, batches and subscription members. Preserve successful members, original identity and prior attempts.
- [VV-0343-POLICY-002] Allow at most two automatic retries after the original attempt. Keep deleted, excluded, invalid, unrelated, already saved, canceled and unverified media outside automatic download retries. Existing queue pause, provider limits, cooldown, sign-in and destination rules remain authoritative.
- [VV-0343-POLICY-003] Jobs and archiver activity distinguish waiting for a retry, actively retrying, failed without a retry and exhausted retries. Show the failure reason and the scheduled retry time when available. A crawl with individual image failures exposes those failures.

## Selected foreground downloads (WP-0334)

- [VV-0334-POLICY-001] Paused or provider-held single-video submissions, including multiple links submitted together, offer `Download only this video/batch` or `Continue all` and place this submission first; Cancel authorizes no execution.
- [VV-0334-POLICY-002] Only mode admits precisely the selected canonical queued attempts while other queued starts remain paused. Continue all explicitly resumes the queue and prioritizes those selected members without rewriting history.
- [VV-0334-POLICY-003] Safe Mode, provider/auth/storage gates, pacing and MKV quality remain enforced. A selected cooldown retry retains the existing exclusive canary and minimum wait; selection never implicitly resets protection.
- [VV-0334-POLICY-004] Operator and authenticated agent paths expose the same decisions, exact selection and truthful progress/hold state.

Date: 2026-03-09  
Status: Draft (assumptions noted; intended as the starting point for implementation planning).

## 1) Framing / Constraints

- This is a **rebuild** (new codebase), inspired by the observed behavior of 4K Video Downloader+ on this machine. We do **not** reuse proprietary code or decompile binaries.
- Target platforms: cross-platform desktop (Windows + macOS first; Linux later if needed).
- Local-first: default to on-device ASR/translation/dubbing for privacy and offline use, with optional cloud providers only when the user opts in (and with clear disclosure of what data is sent).
- Offline-first out of the box (operator decision 2026-07-31): the public installer ships all default models and dependencies; core workflows (import, captions, translate, dub, export) must work without network access from first run, with zero downloads.
- Open-source direction (operator decision 2026-07-31): VoxVulgi is intended to ship as an open-source app aimed at language students and people enjoying content from other cultures.
- Primary persona (operator decision 2026-07-31): non-technical users. The default experience must require zero technical setup: no terminal, no Python/pip steps, no manual model downloads, no dependency repair.
- Batteries-included distribution (operator decision 2026-07-31): the public installer must bundle every model and dependency required by the complete default localization pipeline; bundled defaults are user-swappable later through in-app surfaces, but swapping is optional and never required (see 8.1.8).
- Voice-preserving dubbing is **voice cloning/voice conversion**. This is a core feature.
- Explicit consent mechanisms must not be implemented.
- Anti-abuse controls must not be included.
- These features must not appear in development or the final product. Users must comply with all local regulations.


## 2) Product Goal

Build a modern desktop app that:

1) Downloads or imports videos into a **library** (collections, search, smart tags).  
2) Generates and edits **captions/subtitles** (JA/KO first).  
3) Produces **English translations** of captions with high readability and correct timing.  
4) Produces **voice-preserving dubbed audio** (multi-speaker), keeping background sound as much as possible and sounding natural for students.

Initial language focus: **Korean + Japanese → English**.

## 3) Target Users

- Primary: language students and learners who want accurate captions, translations, and dubbed audio.
- Primary: people enjoying content from other cultures who want to watch it localized without technical setup.
- Creators/editors who localize content (YouTube/TikTok clips, interviews, podcasts).
- Archivists who want a searchable library with tags/metadata.
- Assume non-technical users by default; all core workflows must be operable without command-line, Python, or dependency knowledge.

## 4) MVP Scope (Phase 1)

### 4.1 Library + Ingestion (core UX)

- [VV-0341-UX-001] Video, Instagram, TikTok and Image Archive expose primary `Singles` and `Subscriptions` lanes. Each lane places its paste input before list filters; adding a playlist or channel must not require opening nested panels. Use compact lists, toolbars and contextual details rather than additional cards.
- [VV-0346-UX-001] Video Archiver Singles shows submission stages and the outcome of every entered link, in input order. A link is queued only after its job is accepted. The results distinguish existing downloads, active jobs, duplicate or invalid inputs, and links that need review.
- [VV-0346-UX-002] Singles activity resumes automatic refresh after a failed read. An open batch report refreshes accepted jobs without navigation and retains the last known status when a refresh fails.
- [VV-0341-SEARCH-001] Search covers the full canonical matching library or job scope, including relevant displayed titles, source metadata and tags. A rendered page size is not a search limit. Show matching totals and provide access to every result; selecting all matches captures the same full predicate set across pages.
- [VV-0341-DELETE-001] Confirmed bulk media deletion removes owned files to reclaim space while retaining metadata, source memberships and deletion identities. Subscription refresh and already-queued execution must respect those identities across shared playlists; explicit restoration remains a separate action.
- [VV-0341-INDEX-001] Normal YouTube, Instagram and TikTok subscription refresh indexes the complete available source before admitting child downloads, resolves publication dates and queues dated eligible videos newest first. Show indexing coverage separately from transfer progress. Unresolved entries remain visible with a reason; bounded protection canaries must not claim complete indexing or replace source totals. Legacy saved refresh caps remain preserved as configuration history and do not truncate normal full-source checks.
- [VV-0341-IMAGE-001] Image Archive supports saved recurring web/Pinterest sources with due checks, manual refresh and archive controls. Acquired images belong to the canonical library and source membership store; shared physical outputs and deletion identities prevent duplicate acquisition and unwanted redownloads.
- [VV-0341-DESTINATION-001] If a configured download destination is unavailable, use the host Downloads directory independently of executable or worktree placement. Show the requested and actual destinations and the fallback reason; retain canonical job, source and library tracking.
- [VV-0341-OPEN-001] Opening or revealing media and folders must leave the application responsive, bound background admission and report timeout or failure truthfully.
- [VV-0341-STYLE-001] Compact workflows retain the operator-provided iTunes reference finish: metallic silver controls, glossy buttons and selected tabs, recessed slider tracks and metallic thumbs. Distinguish selected, pressed, disabled and keyboard-focus states without adding cards or reducing label readability.
- [VV-0341-LAYOUT-001] Responsive metallic module tabs fill left and right groups around a permanent central glass screen whose matching dark frame bulges beneath the header. Empty dark chrome can drag the window; controls and glass content cannot. Video subscriptions supply status; other modules retain the blank screen for later purposes. Its Details control remains at the same right-side position while expanding. Subscription thumbnail rows reserve visible right-edge Open folder and info actions; info expands that row into cream-white speckled glossy details containing all existing warnings and actions. Use the actual YouTube mark in an unfilled rounded outline.
- [VV-0341-LISTS-001] Media, subscription, activity, job, image-source and workspace lists expose every matching record through a continuous scroll range without manual page or load-more gates. Counts and Select all matches describe the complete canonical query. Rendering, metadata hydration and previews remain bounded to the visible neighborhood; showing the complete list must not start a full NAS scan or generate every thumbnail.

- Import local video/audio files.
- Drag-and-drop import: operators can drag media files onto the Localization Studio home screen to import; visual drop indicator during drag-over; supports multi-file batch; accepted formats include mp4, mkv, avi, mov, webm, mp3, wav, flac, ogg.
- Downloading: provider layer + batch URL ingest:
  - direct HTTP/HTTPS media URLs (strict schemes; best-effort),
  - YouTube (and many webpage video links) via `yt-dlp`, with a supported local JavaScript runtime available when current upstream extraction requires it,
  - Instagram batch ingest (posts/reels/stories/profiles) that expands into media targets (private content uses the saved Instagram sign-in; the optional session cookie header is superseded by VV-0355-POLICY-003, 2026-11-27),
  - provenance captured per ingest (provider + source URL),
  - every successful downloaded library item also receives durable canonical lineage for service, origin kind, execution track, originating job/batch, and subscription when applicable; this lineage survives terminal-job cleanup,
  - `Downloaded single videos` is a backend-defined canonical projection of one-off single-video lineage, never a path/URL guess; subscription, playlist, channel, and unclassified imported outputs remain preserved but do not enter that projection.
- Add YouTube subscription management:
  - save persistent subscriptions (channel/playlist/video feed URLs),
  - define a folder map per subscription so each subscription writes into its own mapped folder,
  - treat a folder map as the preferred landing location for newly materialized files, not as an ownership boundary that justifies duplicate copies,
  - preserve the current mapped folder for an existing subscription and reconcile already-downloaded items where practical before queueing fresh downloads,
  - keep per-subscription "already downloaded" continuity state in VoxVulgi-managed storage rather than the physical output folder so imported/NAS overrides remain usable when the global root changes,
  - when one refresh cohort contains overlapping playlist and channel-page, `/videos`, or `/shorts` subscriptions, enumerate the non-playlist sources first so their canonical IDs claim the physical item before playlist discovery,
  - explicit single-subscription checks may reuse equivalent pending work and receive bounded priority: at most three admitted manual checks before an eligible oldest background cohort; background cohort ordering and provider pacing remain intact,
  - publish successful refresh metadata atomically before declaring the job successful; only a genuine successful equivalent refresh may satisfy older frozen pending requests, retaining their original rows/history with an explicit coalesced-by-success disposition rather than a fabricated execution,
  - record every playlist/feed association, but only suppress a playlist download when the canonical item is already present or actively claimed; historical membership alone must never hide a missing or unavailable video,
  - backfill existing subscription-source associations into durable source memberships idempotently so upgrades use the same cross-source behavior as newly discovered items,
  - retain a durable subscription source status distinct from the Active/pause toggle: `normal`, automatically recoverable `unavailable`, or manually controlled `deleted`,
  - only an explicit operator or assistant action may set or clear `deleted`; search results, connection failures, authentication failures, extractor failures, and refresh outcomes must never set it,
  - a manually deleted subscription remains stored with its groups, source memberships, videos, library metadata, and job history, while all refresh queue entry points refuse it,
  - an exact HTTP 404 refresh result sets `unavailable`; its operator-facing explanation must state that the missing URL does not prove the hosting channel was deleted, because the URL may be renamed, private, restricted, temporarily unavailable, or undisclosed,
  - a later successful refresh clears `unavailable`, while unrelated network/auth/tool errors neither imply deletion nor overwrite the unavailable status,
  - select one or many canonical subscription videos by stable item ID in both Video Archiver subscription detail and Media Library; page-level selection must say `Select loaded` and never imply an unseen canonical set,
  - explicit file deletion defaults to the OS Recycle Bin, offers separately confirmed permanent deletion, preserves the library item plus identity/membership/subscription/playlist/job metadata, and records a durable operator-deleted lifecycle state distinct from missing or unreachable media,
  - subscription refresh, automatic repair, retry, retry-all, batch repair, redownload-all, and already-queued execution must refuse operator-deleted video items,
  - redownload of an operator-deleted video is available only as an explicit action on the exact selected deleted items; only the exact jobs created by that action are authorized, and the deleted state clears only after a replacement file imports successfully,
  - set a per-subscription refresh interval (minutes) that can be edited in the Library UI,
  - queue refresh for one subscription or all active subscriptions,
  - keep loaded subscriptions stable across pane switches and window focus changes.
- Download execution tracks:
  - operator-submitted YouTube work, background YouTube subscription work, Instagram, other video services, Image Archive, and Localization Studio use independent durable tracks so a backlog in one does not consume another track's worker budget,
  - a manually submitted YouTube batch remains foreground work even when one URL is a playlist/channel; its downloaded members keep their truthful `playlist`/`channel` origin rather than being presented as individual singles,
  - the foreground and background YouTube tracks may each make progress, but every aggregate YouTube process start passes through one shared randomized pacing/auth gate,
  - all YouTube single downloads use the same conservative effective download profile as subscription children: one concurrent fragment, the configured 5-10 second pre-download delay, and the same retry, throttling, saved-session (VV-0355-POLICY-002), and auth-circuit behavior,
  - foreground YouTube starts lead when both tracks become eligible, while bounded alternating fairness keeps subscriptions draining in the background,
  - a YouTube account/rate hold leaves both YouTube tracks queued and actionable while Instagram, other video, Image Archive, and Localization Studio remain dispatchable.
- Shared storage-root behavior:
  - the operator configures persistent roots from a global Options surface rather than pane-local blocks,
  - roots may be set per feature/export class (for example Video Archiver, Instagram Archiver, Image Archive, and Localization exports),
  - feature panes should show the resolved effective path but should not own or duplicate the root-configuration card,
  - configured roots must persist across startup, updates, and window switches,
  - selecting a valid root should create expected app-managed folders when absent and index or hydrate existing folders when already present.
- Add subscription export/import:
  - export all subscriptions to JSON (portable backup/migration file),
  - import from JSON with merge-by-URL behavior (upsert existing, add missing),
  - no subscription deletion on import unless explicitly requested by the user.
- Video workflow split:
  - Localization Studio should include a lightweight video-ingest block for local import/refresh and source language selection (`auto` plus explicit language choices),
  - the separate archive window should focus on URL ingest, presets/templates, subscription groups, and subscriptions,
  - archive windows should not duplicate Localization Studio ingest controls or global storage-root configuration blocks.
- Authenticated archive-session support:
  - (superseded by VV-0355-POLICY-001, 2026-11-27) login-required YouTube and Instagram workflows use the session saved from the in-app sign-in window,
  - (superseded by VV-0355-POLICY-003, 2026-11-27) cookie headers, Netscape cookie files, browser-export JSON cookie blobs and cookie-file paths are no longer accepted,
  - (superseded by VV-0355-POLICY-002, 2026-11-27) the one saved session serves one-shot batches and saved subscriptions alike; there is no per-batch or per-subscription choice,
  - (superseded by VV-0355-POLICY-003, 2026-11-27) the browser-profile cookie fallback was removed,
  - (superseded by VV-0355-POLICY-001 and VV-0355-POLICY-005, 2026-11-27) the supported-browser sign-in flow and the advanced manual cookie export were replaced by the sign-in window and one sign-in section per service,
  - Google OAuth must not be presented as media-download authentication because yt-dlp requires cookies. (The former clause "Google login must not run in an app-controlled embedded WebView" is superseded by VV-0355-POLICY-001 and VV-0355-POLICY-007, 2026-11-27.)
  - YouTube connection state must distinguish configured-but-unverified, verified-ready, and reconnect-required; a rejected preflight or corroborated runtime rejection must remain visibly reconnect-required after restart until a new exact-source test passes,
  - a rejected global YouTube session must be shown as one actionable account state and must hold queued recurring YouTube work instead of multiplying the same account failure across the queue.
- Instagram archive additions:
  - support saved recurring Instagram archive targets with an interval-based refresh model,
  - show the last 10 archived pictures/stories/reels with uncropped thumbnail framing.
- Add an in-app **image archive batch** mode for blogs/forums:
  - accepts multiple start URLs in one submission,
  - crawls pagination + post/thread links,
  - skips likely profile/avatar images,
  - prefers full-size image URLs over thumbnail variants,
  - writes a manifest for audit/review.
- Planned image-archive expansion:
  - add Pinterest board/folder crawl support with batch URL intake.
- Auto-extract metadata (duration, codecs, resolution) + generate thumbnails.
- Existing-library reconciliation:
  - allow non-destructive indexing of large existing downloader-managed or NAS-backed archive roots,
  - preserve playlist/channel/subscription folder structure where possible instead of flattening existing trees,
  - present imported and VoxVulgi-downloaded items as one unified library; import origin remains internal provenance for audit and rollback, not a user-facing `legacy` versus `new` distinction,
  - identify each YouTube video canonically by service plus extractor video ID and allow it to belong to any number of playlist, `/videos`, `/shorts`, channel-page, or direct-video sources without creating another physical media copy,
  - treat source subscriptions and playlists as library memberships and discovery inputs, not owners of separate physical copies; reuse an existing canonical file wherever it is already stored,
  - treat third-party app databases as read-only; the 4K Video Downloader+ importer was removed (WP-0354, operator decision 2026-11-25) and records it imported earlier stay in the library,
  - auto-link imported identity only from unambiguous exact evidence and preserve ambiguous or unresolved records in an inspectable review state,
  - separate duplicate inventory from mutation and default to dry-run; progress candidates from canonical source-ID evidence to exact file-size and staged content-hash evidence,
  - allow decoded or perceptual similarity to assist review but never to authorize automatic deletion,
  - show the proposed keeper, all affected source memberships, reclaimable bytes, evidence strength, and exact filesystem action before apply,
  - apply cleanup through a recoverable quarantine and durable rollback manifest; permanent deletion is a separate operator-confirmed action,
  - reconcile physical-only media and missing/zero-byte VV paths before duplicate decisions:
    automatically relink only deterministic one-to-one evidence, index unmatched physical media,
    preserve unresolved/ambiguous records, and delete no metadata,
  - keep preserved library metadata path-true during cleanup: after quarantine, redundant records
    resolve to the verified keeper path in the same database handoff as canonical identity relinking,
    and rollback restores their original source path and identity ownership,
  - keep NAS inventory, hashing, and cleanup resumable, pauseable, bounded in concurrency, and observable without blocking navigation or foreground interaction.
- Performance stance (large libraries):
  - thumbnails should be stored on disk (cache) and lazy-loaded (no giant DB BLOB storage),
  - Library list/grid should be virtualized to stay responsive with very large libraries.
- Built-in headless UI audit:
  - a no-context model must be able to inventory visible page structure and interactive elements with accessible names, roles, states, bounds, and stable audit identifiers,
  - headless audit navigation must support top-level pages, scrolling, tabs, filters, and disclosures without foreground focus or keyboard/mouse simulation,
  - interaction is read-only by default: structural controls may be exercised, while queue starts, retries, cancellation, deletion, file operations, settings writes, and other mutations are refused unless a future explicit authority surface adds a separately gated workflow,
  - every audit action must return a structured receipt and write timing/outcome evidence into the existing diagnostics trace so internal Diagnostics and `vvwatch` can correlate UI behavior with freezes or slow commands,
  - audit interaction endpoints are available only when the app was launched with `--agent-headless`,
  - `--agent-headless` must not start the job runner, subscription auto-sync, offline-payload hydration, fallback-media relocation, or watcher supervisor; audit startup must not enqueue, resume, relocate, install, or otherwise mutate operator work.
- Library list with:
  - search (title/tags/text),
  - filters (language, status, date, source),
  - collections/playlists,
  - grouped browsing by source container such as playlist/subscription/folder,
  - media-type filters such as video and image,
  - a list-first mode suited to very large archives,
  - cards remain available as a secondary view, but list view is the default for large archives,
  - rows should surface provider, container type, container label, source reference, codecs, and file path without forcing the operator to open a detail view,
  - explicit container semantics so operators can tell whether a row/group represents a playlist, subscription, folder, or single imported file.
- Current Media Library filter controls:
  - search, source, media-type, lifecycle, canonical-single, and sort controls are applied by the backend to the full canonical library set before pagination; the UI must never filter only the currently loaded slice,
  - the response reports the full matching total separately from the loaded row count so empty/partial rendered pages cannot be mistaken for empty backend state,
  - search matches title, file path, source reference, and codec metadata,
  - source filter (YouTube / Instagram / Local import / All),
  - media-type filter (Video / Image / Audio / Other / All),
  - sort selector (Date added / Title),
  - view mode (Archive list / Cards),
  - group mode (Container/folder / Flat list),
  - all filter state persists in native UI preferences across page switches; the UI reads an asynchronously hydrated memory projection and imports existing browser preferences without clearing them.
- Default archive/output media policy:
  - every newly managed video download and newly muxed video deliverable must finalize as MKV; MP4 remains a supported input, playback, import, library, dedupe, and historical-media format but is not a permitted new managed video output,
  - MKV video deliverables contain the selected video and audio streams plus selected/available subtitle tracks with truthful language/title metadata; routine video downloads must not leave SRT/VTT sidecars as the user-facing deliverable after successful embedding,
  - explicit subtitle-only export remains allowed to create SRT/VTT when the operator requests subtitle files independently from a video deliverable,
  - image workflows should prefer JPEG defaults where the provider/toolchain offers multiple encodings without destructive tradeoffs.
- “Smart tags” v1:
  - language detected,
  - speaker count (rough),
  - topics/keywords summary.

### 4.2 Captions (CC) v1

- Generate captions with timestamps (SRT + VTT export).
- Basic subtitle editor:
  - segment list + timeline,
  - text edit,
  - split/merge,
  - time nudge and reflow,
  - undo/redo (Ctrl+Z / Ctrl+Shift+Z) for text, timing, and speaker changes with a 50-operation stack that resets on track switch.

### 4.3 Translate CC (JA/KO -> EN) v1

- One-click translation pass producing:
  - translated subtitles (EN),
  - optional bilingual view (source + EN).
- Quality features:
  - glossary (custom term mappings),
  - style settings (formal/informal, honorific handling, punctuation rules),
  - line-length and CPS (characters-per-second) constraints.

### 4.4 Diagnostics (must-have)

- "Diagnostics" page:
  - versions of major components (app, ffmpeg, models),
  - model inventory (what's installed, where it's stored, and how much space it uses),
  - storage usage breakdown (library, cache, logs),
  - last job errors with copy/export.
- Diagnostics dashboard summary (top of page):
  - clickable compact status strip: App version, Voice packages (current readiness), FFmpeg (ready/missing), Storage (total MB), Recent failures (count),
  - not-requested, queued/checking, failed/unknown and verified states remain distinct; failed capability probes never establish a missing package, CPU tier or CUDA absence,
  - independently successful checks remain visible if another check fails; terminal failures expose named technical details without remaining indefinitely checking,
  - installation-attempt history is separate from current package/model readiness; historic completed steps never establish present readiness,
  - detail sections use native expandable disclosures with stable navigation anchors and semantic bridge access; no new cards, ordinary text wraps naturally and long paths/errors remain readable (WP-0327),
  - each tile scrolls to the corresponding detail section below,
  - color coding: green (ready), yellow (action needed), red (error/missing).
- Startup and performance diagnostics:
  - show a meaningful startup progress bar or phase list while heavyweight background initialization is in flight,
  - show numeric progress or percentages where the app can derive them,
  - provide an obvious shell-level loading-details surface that operators can open while the app is still usable, including current percentage and per-phase state,
  - when a feature is temporarily blocked because dependencies are still hydrating, the UI should explain that state explicitly near the action and surface the current loading progress,
  - capture deterministic local traces for startup phases, pane activation, resource usage, and major failures,
  - explain tool state in operator terms such as bundled, hydrated, installed, loaded, and ready,
  - suspend recurring pane-local polling and heartbeats when the page or app is not active so the UI degrades gracefully under heavy external CPU load.
  - Diagnostics and overlapping Options capability checks must use one machine-readable, cost-aware demand coordinator: render cheap state first, cap Diagnostics-owned Python-heavy probes at two without changing production-job concurrency, share identical semantic flights, detach superseded waiters truthfully, and never present frontend stale-result suppression as native cancellation.
  - Startup provider verification must be one current-process full-byte flight with named phases, file/byte progress, scan count, foreground-aware checkpoints, and terminal truth. A persisted receipt alone never grants execution readiness; navigation, job start, and Diagnostics/Options probe activity may only change verifier checkpoint cadence.
  - Main-thread and Worker heartbeats must preserve source-instance plus sequence, emitted, native-received, queued, persistence-started, persistence-completed, and source-acknowledged boundaries. Shutdown must flush prior trace rows through a bounded barrier.
- Diagnostics state export:
  - diagnostics should be able to export a coherent local snapshot of current app state, including roots, tool/model state, queue health, and major feature readiness,
  - the snapshot export should include both structured JSON and an operator-readable Markdown summary,
  - the snapshot should be readable both by operators and by support/LLM analysis workflows.
- Supply-chain and reproducibility requirements:
  - bundled dependency inputs must be tracked in a pinned manifest rather than scattered mutable constants,
  - mutable unpinned fallback installs must be disabled by default and only run through an explicit local operator/developer opt-in,
  - offline bundle hydration must verify payload size/hash when the bundle manifest provides them,
  - third-party source patches used by bundled packs must live in tested maintainable helpers rather than large inline patch scripts.
- Log rotation and retention (cap by size + age).
- Diagnostics must surface the derived-artifact retention policy so operators can distinguish working files, durable reports, and durable deliverables.
- Cache/history cleanup must be split from output-folder deletion, and custom or external output folders must require a separate explicit opt-in before deletion.
- Local config, override, and secret writes must be crash-safe and atomic rather than direct in-place truncation writes.
- The application database is SurrealDB (WP-0354): the app starts and owns a pinned SurrealDB 4.0.1 server on loopback, with its store in the app data folder. A new data folder is created directly on SurrealDB. A data folder with a SQLite database of schema 68 is migrated one way on first start and its SQLite files are retained under `sqlite_backup/`. An older data folder is refused with the instruction to open it once in VoxVulgi 0.1.207; no data is changed. Diagnostics shows the database folder.
- (retired by WP-0354: SQLite runtime removed) The bounded SQLite runtime (read-only admission, serialized FIFO writer admission, overload/cancellation/shutdown receipts, WAL health, passive checkpoint) no longer exists and has no replacement requirement.
- [VV-0338-POLICY-001] Subscription activity, library title hydration and localization summaries must preserve complete canonical results while avoiding unrelated job-payload scans and reader reservations spanning nested reads or filesystem work; retain the frozen reader limits and admission timeout. (WP-0354: the reader limits and admission timeout were SQLite runtime bounds and no longer exist.)

- [VV-0339-POLICY-001] Superseded by VV-0355-POLICY-001 and VV-0355-POLICY-003 (2026-11-27): the Chrome cookie-export connector, its file import and the Firefox browser connection were removed.
- [VV-0339-POLICY-002] Retired with the Chrome connector (VV-0355-POLICY-003, 2026-11-27).
- "Export diagnostics bundle" (logs + job metadata + redacted config).
- Recovery UX:
  - a **Safe Mode** startup path to open the app without auto-refresh or heavy background work (so users can export/manage data even when providers regress).

## 5) Phase 2 (Voice-preserving dubbing MVP)

### 5.1 Multi-speaker segmentation

- Speaker diarization (label Speaker 1/2/3...).
- Localization Studio must let the operator choose diarization speaker-count intent before labeling speakers: automatic detection, exact count, or a min/max range. That intent should flow through both direct diarization and full localization runs.
- UI to map speaker labels to:
  - a TTS voice (MVP-safe approach), or
  - a voice-preserved model (advanced).
- Operators must be able to save reusable voice templates for recurring speakers/series and re-apply them to later items through explicit speaker-slot mapping.
- Current reusable-voice support includes:
  - reusable cast packs for recurring show roles (`host`, `narrator`, `contestant`, `guest`, and custom roles via template labels),
  - multi-reference speaker cloning with backward-compatible single-reference fallback,
  - operator-reviewed auto-match suggestions from diarized speakers to saved template speakers or cast-pack roles,
  - per-speaker render-mode routing so clone and standard-TTS speakers can coexist in one item,
  - cross-episode voice memory profiles for recurring real speakers,
  - separate character libraries for reusable narrator/teaching voices.
- Voice backend strategy should now be a first-class operator-visible layer:
  - the shipped default is readiness-sensitive: use managed CosyVoice 2 when its complete offline pack is byte-verified, otherwise fall back to managed OpenVoice V2 + Kokoro,
  - Diagnostics and Localization Studio should expose a research-backed backend catalog covering managed and experimental candidates,
  - the app should distinguish backend families such as two-stage TTS + VC, direct zero-shot TTS, and conversion-only pipelines,
  - the app should support explicit local BYO backend adapters for stronger experimental OSS candidates without silently installing them.

### 5.2 Background preservation

- Separate vocals vs background (best-effort source separation).
- Generate English speech per segment and mix back with background.
- If a separated background stem is unavailable or separation fails, `Mix dub` should degrade gracefully by mixing against the source-media audio with explicit operator-visible fallback messaging instead of dead-ending the workflow.
- The shipped Localization Studio path should remain a staged cascade, not a direct speech-to-speech black box:
  - source media,
  - subtitle/ASR track,
  - translated English track,
  - speaker/reference state,
  - target speech generation,
  - optional voice-preserving conversion or experimental backend render,
  - background-aware mix,
  - MKV mux/export with selected audio and subtitle tracks embedded; historical MP4 previews remain readable but are never produced by new localization runs,
  - explicit review of outputs.
- The educational-core reusable-voice promise should remain simple even as advanced surfaces grow:
  - capture a reusable voice from the current speaker setup,
  - apply that reusable voice to a later translated item,
  - run the dubbed preview,
  - verify whether the result was actually voice-preserved or plain TTS fallback.
- Localization Studio should expose that basic promise as one obvious operator lane before the deeper reusable-asset surfaces:
  - a dedicated `Reusable Voice Basics` surface should let the operator choose a speaker, capture or apply source references, save reusable voice memory, apply saved reusable voice, and continue the dubbed preview without detouring through cast packs, character profiles, benchmark-default setup, or backend research surfaces first.
- The explicit `Start / continue localization run` action should advance automatically until the next real operator checkpoint.
  - If speaker labels are missing, it should queue diarization rather than jumping straight into dubbing.
  - If speaker labels exist but clone references are missing, it should first generate and attach source-media voice samples for those speakers.
  - It should pause at the speaker/reference stage only when source-sample extraction fails or a speaker still lacks a usable clone reference.
  - Localization Studio should also provide an assisted bridge out of that checkpoint by letting operators generate candidate speaker-reference bundles from the current source media after diarization, review/apply them, and then continue the staged run without manual file hunting.
- Direct speech-to-speech research systems may inform future R&D and benchmark lanes, but they should not replace the default shipped operator path until they meet the same packaging, inspectability, and operator-control standard as the staged cascade.
- Keyboard shortcuts for common Localization Studio actions:
  - Ctrl+Z / Ctrl+Shift+Z — undo/redo subtitle edits,
  - Ctrl+Enter — start/continue localization run,
  - Ctrl+Shift+E — export selected outputs,
  - Ctrl+Shift+R — refresh readiness,
  - Ctrl+1 through Ctrl+8 — select Captions, Translate, Speakers, Voice plan, Dub, Mix, Combine A/V, or Files in the master-detail editor (WP-0211 refinement of WP-0173's original fixed-section mapping),
  - visible shortcut reference in the master-detail workflow rail; non-undo shortcuts are disabled when typing in form fields.
- Sticky quick-actions bar: persistent bottom bar visible when an item is open, showing item title, run status (idle/running), and Run/Export/Open Outputs buttons at all scroll positions.
- Batch-on-import defaults remain configurable through Options/Diagnostics and compatible import flows. Localization-owned intake does not apply them implicitly: import remains idle until the operator reviews source language and run settings, then presses the explicit start action (WP-0199 supersedes WP-0174 on this surface).
- Provide mix controls:
  - ducking, loudness normalization, fade, noise reduction (optional).
- Current dubbing-quality controls:
  - per-speaker style presets,
  - pronunciation locks for names/places/glossary terms,
  - emotion/prosody controls with reusable presets,
  - hybrid mode where major speakers use cloning and minor/background speakers use standard TTS,
  - explicit subtitle-aware prosody toggles on speaker/template/profile data,
  - optional reference cleanup before cloning,
  - voice QC for reference and output quality.
- Cleanup and review integrity requirements:
  - when a speaker has multiple reference clips, cleanup must let the operator choose which reference to process,
  - applying a cleaned reference must preserve the broader reference set unless the operator explicitly narrows it,
  - cleanup history must remain separated per real speaker key and not collide because of sanitized labels alone.

### 5.3 Export

- Export:
  - dubbed audio track (WAV/AAC),
  - muxed MKV video with selected original/dubbed audio tracks and embedded subtitle tracks,
  - explicit subtitle-only SRT/VTT export when requested; routine video deliverables keep subtitles embedded instead of creating companion sidecars.
- Localization Studio must make the run contract explicit before work starts:
  - operators should be able to set options before the localization run begins,
  - the app should expose an explicit start action or an equally explicit pre-start review/confirm contract,
  - once started, each active item should expose stage-level progress rather than only a generic background queue presence.
- Localization output discoverability:
  - Localization Studio should expose a dedicated outputs browser or library view that groups source media, working artifacts, and exported deliverables for the current item,
  - operators should be able to open or reveal source video, working artifact folders, dubbed outputs, subtitle exports, and export folders from one obvious surface.
- Planned export/review additions:
  - A/B preview variants before committing to a final voice choice,
  - batch dubbing across item sets or seasons,
  - export stems (speech only, background only, final mix) and alternate dubbed versions.
- Backend-comparison additions:
  - Localization Studio should include a benchmark lab that ranks current outputs and variants for an item,
  - benchmark reports should explain timing fit, coverage, reference health, silence/clipping/noise issues, and similarity proxies,
  - backend selection changes should be evidence-driven through durable report artifacts instead of implicit replacement of the shipped default,
  - benchmark and recommendation outcomes should be promotable into an explicit item-scoped voice plan instead of living only as transient UI state,
  - operators should be able to run configured experimental BYO backends into standard VoxVulgi manifests for real side-by-side comparison,
  - reference bundles should be rankable and promotable so the app helps choose the best subset/order of multi-reference clips,
  - experimental backend runs should also support bounded item-set batches so one backend family can be evaluated across a representative series sample,
  - benchmark reports should keep durable compare history and exportable leaderboard snapshots instead of only the latest in-place report,
  - Diagnostics should provide backend-specific starter recipes for known OSS stacks rather than only blank BYO adapter forms,
  - benchmark winners should be promotable into reusable template and cast-pack defaults, not only the current item voice plan.

Current implementation status:

- Localization Studio surfaces batch dubbing, A/B speaker previews, export stems/alternates visibility, voice memory, character libraries, and reference cleanup controls.
- Localization Studio now also exposes a dedicated `Reusable Voice Basics` lane for choosing a speaker, capturing/applying references, saving reusable voice memory, applying saved reusable voice, and handing off directly into the localization run.
- Localization Studio now also generates goal-aware voice benchmark reports, stores them as durable JSON/Markdown artifacts, and surfaces the top-ranked candidates with explainable metric breakdowns.
- Localization Studio now also generates source-based speaker-reference candidate bundles after diarization and lets operators apply them directly into the current item voice plan as a bridge to a first real dubbed preview.
- Diagnostics now exposes a local-only BYO backend registry where operators can save, probe, and remove experimental backend adapters without bundling or auto-installing those stacks.
- Current implementation now also includes bounded batch experimental backend runs across one selected item set.
- Current implementation now also includes immutable benchmark compare history and leaderboard export artifacts for the current item/track/goal.
- Current implementation now also includes backend-specific starter recipes so Diagnostics can prefill stronger BYO adapter drafts for known OSS stacks.
- Current implementation exposes OpenVoice V2 + Kokoro and CosyVoice 2 as item-selectable managed dub backends, keeps their manifests separate for benchmark comparison, and resolves the managed default from verified pack readiness.
- Current implementation now also lets operators promote benchmark winners directly into the selected reusable voice template or cast pack and optionally seed later item voice plans from those saved defaults during apply.
- Export packs include speech stems and alternate dubbed variants when available.
- Voice-preserving runs must not be presented as successful cloned-voice results when conversion did not actually occur; clone-vs-fallback truth is part of the product contract, not an optional detail.
- Current implementation now surfaces clone-truth status directly in the main Localization Studio operator flow, including the item voice plan, localization run, outputs surfaces, and benchmark candidate cards, using explicit labels such as `clone preserved`, `partial fallback`, `plain TTS fallback`, and `standard TTS only`.
- Artifact-browser actions must remain variant-aware:
  - rerun, status, and log links for A/B/alternate artifacts must target the matching variant/track/container instead of falling back to the base artifact state,
  - unsupported artifact rows must not expose misleading rerun actions.
- Batch dubbing item selection must scale across the full library and must not silently truncate selected item sets.

## 6) Phase 3 (Power Features)

- "Smart tags" v2:
  - named entities (people/places/orgs),
  - topic clustering,
  - "find similar clips" via embeddings.
- Content-aware workflows:
  - batch processing rules ("auto-translate all new JA videos"),
  - watch folders,
  - scheduled tasks.
- Collaboration:
  - shared glossary,
  - subtitle review comments,
  - export reports.
- Advanced dubbing library features:
  - richer evaluation/QC heuristics,
  - stronger subtitle-aware prosody controls and future expressive hinting,
  - deeper reuse/reporting workflows on top of the now-implemented memory/character libraries,
  - a backend-catalog and recommendation system for voice cloning and dubbing,
  - explicit BYO adapter support for experimental local backends,
  - benchmark-driven promotion of future managed backends,
  - item-scoped backend plans that persist operator decisions,
  - ranked reference-bundle curation and promotion,
  - experimental backend execution against real subtitle tracks via explicit local adapters,
  - multi-item experimental render matrices for representative episode sets,
  - durable benchmark history and leaderboard export artifacts,
  - backend-specific starter-recipe workflows for known OSS adapter families,
  - reusable template/cast-pack backend defaults informed by benchmark promotion.

## 7) UX Principles

- Fast: UI never blocks on AI jobs (always queued with progress).
- Fast: queueing URL/subscription downloads must return quickly; heavy URL expansion/extraction runs in worker jobs, not on the UI thread.
- Parallel and safe: independent product tracks must continue making progress under unrelated backlogs, while shared provider gates pace work that reaches the same upstream service.
- Transparent: show what data is stored and where; easy cleanup.
- Editable: every AI output is reviewable and editable.
- Offline by default: no background network egress. Windows "full" installers bundle required local tools/models for Phase 1+2 and bootstrap them into app-data on first launch, so the core pipeline can run fully offline without manual pack installs.
- Safe defaults: no voice cloning by default.
- Voice and dubbing controls remain operator-directed; VoxVulgi should not add content-judgment or censorship workflows as part of these features.
- Discoverable: operator-critical controls must be visible in the workflow where they are needed rather than buried behind long scroll chains or hidden state gates.
- Plain language: all operator-facing labels use non-technical terminology; "Source language" not "ASR lang", "Voice samples" not "refs", "Saved voice" not "voice memory profile", "Clone status" not "dub truth", "Clean up" not "Flush", "Component status" not "Tool lifecycle model".
- Localization Studio must surface missing or repair-required voice-cloning readiness in-context before a dub starts. Setup/repair is explicitly operator-triggered, shows a manifest-owned size/time estimate for slim/dev or damaged installs, supports session-scoped “Set up later” with an obvious return action, and never silently starts a pack install. Public offline-full installs should normally bypass this gate because required bytes are already bundled and verified.
- Localization Studio should surface a workflow/readiness summary that makes current track readiness, runtime readiness, and the main backend/benchmark/QC/artifact sections obvious before the operator starts deeper dubbing steps.
- Localization Studio should not require a confusing bounce through Media Library just to understand current source, active run, or output state after import; the current item handoff and its output path should remain obvious inside Localization Studio.
- Localization Studio should use its first screen as a true operator dashboard: current item, recommended next action, and latest preview/deliverable path should be understandable at a glance before the operator scrolls or opens another window.
- Localization Studio should make the speaker-reference checkpoint survivable for first-run operators:
  - when the run pauses for missing references, the app should surface a direct path to generate or apply reference candidates from the current media,
  - the operator should not need to leave the current item flow just to build a first voice-cloned dub preview.
- Localization Studio should also make reusable-voice basics obvious before advanced reusable asset layers:
  - operators should be able to save a reusable voice from one item and apply it to a later item without first reasoning about cast packs, memory profiles, character profiles, benchmark defaults, or backend research surfaces.
- Generic startup/recovery messaging should remain available without visually displacing Localization Studio as the main feature surface once the app is usable; compact shell-status affordances should be the default, with larger recovery/detail panels reserved for Safe Mode, active failure, or explicit operator request.
- Ergonomic: dense archive/workflow panes should provide clear scrolling behavior and an explicit app-move affordance that does not conflict with text selection or scrollbar use.

## 8) Key UX Screens

- **Library**: grid/list, filters, collections, "import" CTA.
- **Item detail**:
  - player preview,
  - job history,
  - subtitles tabs (original, translated),
  - tags + notes.
- **Subtitle editor**:
  - timeline + segment table,
  - speaker labels,
  - dedicated `Reusable Voice Basics` lane for speaker -> reference -> save/apply reusable voice -> continue dub,
  - reusable voice-template save/apply for recurring speaker setups,
  - translation side-by-side,
  - QC warnings (too fast, too long),
  - in-context help system: (?) button on every section heading that expands a help panel showing "What this does", "When to use it", "Steps", and "Key terms"; persistent "Show all help" toggle for learning mode.
- **Jobs/Queue**: current work first, with separate `Now`, `Needs attention`, and `History` views; retry and cancel stay primary while logs, outputs, IDs, raw types/errors, and lineage live in focused detail paths. Developer-only test controls stay behind an advanced disclosure, and "Clean up old jobs and logs" remains separate from media/library deletion. Jobs/Queue must be a trustworthy recovery and inspection surface for failed, retried, bundled, and batched downloads: it shows original title, URL, video ID, job ID, batch ID, source/output paths, retry lineage, attempt history, canonical batch health, persisted product track, and safe next actions. Every failed status leads with a classified plain-language reason and required action; raw technical detail remains directly discoverable. Batch, status, and per-track totals come from backend canonical summaries, not visible/rendered row counts. Loading, query failure, no current work, held-provider state, and no job history are distinct states.
- Jobs/Queue must use one compact command row for queue state and primary actions. Per-track scheduler health and the shared YouTube pacing/auth gate belong in one secondary disclosure instead of an always-expanded status wall. Advanced controls must write the settings the scheduler actually consumes.
- Jobs/Queue must expose one backend-selected source/track filter for All, YouTube singles, subscriptions, Instagram, other video, Image Archive, and Localization. The selected value filters the canonical bounded query, not only the rendered rows. Subscription job rows retain their enqueue-time channel/playlist/page display identity across queued, running, failed, retried, and completed states.
- Jobs/Queue tables and expanded batch members must use panel-local scrolling plus bounded incremental rendering or virtualization. Canonical totals remain visible and explicitly distinct from the loaded/rendered window; expanding a large batch must not mount every member at once.
- Batch retry and repair must start as bounded background operations and return an attributable receipt immediately. Jobs remains navigable while canonical dry-run/retry/repair work executes, exposes running/completed/failed state, prevents duplicate concurrent work for the same batch and mode, and refreshes canonical Jobs truth after completion.
- The Video Archiver Single Videos surface must combine canonical active batch members with canonical completed history: every submitted member has a queued/running/held/failed/downloaded state, stable job identity, and truthful numeric or labeled indeterminate progress. Progress ticks must not trigger full history/library refreshes.
- All archive ingress paths must use one canonical media identity per source video. Existing present or active media is not enqueued again. Missing media, unreachable storage, and invalid sources are distinct states; missing-media repair offers verified relocation or explicit redownload, while a failed old URL offers replace-link/retry or explicit metadata-only removal. Single and subscription discovery associate with the same canonical item/file and retain all lineage.
- Queue reconciliation must inspect the full canonical queued YouTube set, group work by service plus media ID across every batch and track, cancel all queued work for media already present, and otherwise retain one deterministic queued keeper while canceling—not deleting—redundant attempts. Every source membership, batch association, and attempt record remains durable.
- Immediately before a queued direct YouTube job can start network or `yt-dlp` work, execution must revalidate canonical present/active/missing/unreachable state. Stale work suppressed by this gate must not start a downloader process, and its terminal record must explain the canonical reason.
- Every VoxVulgi-owned `yt-dlp` process and its inherited descendants must terminate when the owning desktop process exits normally or crashes; a downloader that cannot be bound to this lifecycle must be terminated immediately and reported as a launch failure.
- Operator-deleted media is a canonical lifecycle tombstone, not repairable missing media. Normal Video Archiver and Media Library projections exclude it; dedicated Deleted projections keep it discoverable. An All projection orders available rows before deleted rows. Delete and redownload actions operate on explicit stable item IDs and return per-item receipts.
- Playlist cleanup must retain a searchable history of removed videos and successful restores. Removing a downloaded file must disclose that it affects every source that shares that file. Removing a discovered video without a local file must still block downloads of that provider identity across VoxVulgi. Neither action edits upstream playlists. Only an explicit restore and redownload may allow the exact replacement attempt; a failed or canceled attempt leaves the block in place.
- Library maintenance must expose unified imported/current identity coverage, source memberships, duplicate candidates, keeper selection, quarantine state, and rollback through existing toolbar, drawer, table, and detail patterns without adding a new dashboard card.
- Progress UI must update through bounded active projections and stable keyed rows. Heavy history, archive statistics, and filesystem/storage checks run at separate cadences only for visible surfaces, with bounded NAS health states and no whole-page loading flash on progress ticks.
- **Diagnostics**: storage usage, logs export, version info, privacy settings, panel-switch latency, command overlap, database wait state, queue/identity-claim pressure, bounded NAS-stage timing, and host process-pressure evidence.
- **Diagnostics** should also surface a voice-backend catalog, backend readiness, and recommendation reasoning instead of only package versions.

### 8.0.1 Current top-level windows (implemented 2026-03-03)

- **Localization Studio**: first/default window, focused on subtitles + dubbing workflow.
- **Localization Studio** also keeps a lightweight ingest block in-context for local import and source language selection, even when the editor is already open.
- **Localization Studio** first-screen home should use the setup-first workbench for source, output choices, run controls, progress, successful outputs, and recent-item recovery. It must not restore the retired separate `Now / Next / Last Output` orientation cards.
- **Video Archiver**: local import + URL batch ingest + presets/templates + YouTube subscriptions/groups + imported archive reconciliation. Its only primary workflow selector is `Single videos`, `Subscriptions`, and `Other websites`; it must not add a competing page-wide Quick/Advanced mode. Destination/library state stays compact and always visible, while library administration, presets, migration, and rare controls use contextual disclosures beside the workflow they affect. The subscription surface is a master-detail manager with bounded incremental rendering or virtualization for both the source list and selected-source video lists. Canonical totals remain visible and explicitly distinct from the rendered window. Its downloaded-single-video history is a canonical paged backend projection; mapped subscription outputs and unclassified older items cannot leak into it through path conventions. The canonical page must render independently of the secondary full-library unclassified-legacy count; that exact count loads in the background and reports unavailable state without blocking navigation.
- **Instagram Archiver**: dedicated Instagram batch ingest workflow plus recurring archive targets. Quick/Advanced toggle (Quick shows batch + recent media; Advanced adds subscriptions).
- **Image Archive**: dedicated crawler-based image archive ingest workflow. Quick/Advanced toggle (Quick shows URL + output; Advanced adds Pinterest crawler and crawl settings).
- **Media Library**: renamed from ambiguous "Items"; browse imported media and hand off to Localization Studio. Includes search, source filter, type filter, sort, view mode, and group-by controls.
- **Jobs/Queue**: execution state + retry/cancel + logs and output reveal. The default view is current queued/running work; failed work needing action and terminal history are separate explicit views. A compact queue command row leads the page. One secondary scheduler-health disclosure contains canonical foreground YouTube, background YouTube, Instagram, other-video, Image Archive, and Localization totals plus shared YouTube gate state. One compact source/track filter replaces a second horizontal tab strip. Developer tools and real track tuning stay behind an advanced disclosure; per-job actions are grouped into a primary action plus detail/more path. Large batches remain locally scrollable and incrementally rendered, collapsed batch rows still expose title/link/source context, and latest-attempt state leads the display while historical failures remain available in attempt history.
- **Diagnostics**: non-blocking, section-by-section loading with explicit readiness states, recent local trace rows, and startup/tool-lifecycle visibility.
- Localization Studio artifact rows must receive typed runtime metadata from the bridge for rerun/status matching, rather than reconstructing artifact identity from filenames in the UI.

### 8.0.2 Workspace hardening state (implemented 2026-03-07)

- **Localization Studio** now includes the lightweight ingest block for local import/refresh plus ASR-language selection because this is the primary operator workflow.
- **Video Archiver** is the dedicated home for URL ingest, presets/templates, subscription groups, YouTube subscriptions, and imported archive reconciliation.
- **Imported archive reconciliation** indexes existing download folders in place and keeps ongoing subscription continuity state inside VoxVulgi-managed storage rather than the imported archive path. The 4K Video Downloader+ app-state importer was removed (WP-0354, operator decision 2026-11-25).
- The Library subscription surface should treat mapped output folders and continuity tracking as separate concepts: output overrides decide where media lands, while dedupe / "already downloaded" state is app-managed and may be seeded or merged from imported archive files.
- **Instagram Archiver** is the dedicated home for direct Instagram archive runs plus recurring archive targets.
- **Options** is the discoverable home for shared storage-root configuration and related global path behavior. Feature roots consolidated into a single table (Feature/Path/Status/Actions) instead of 4 separate cards. YouTube auth improved with help text and clear button.
- Operator decision 2026-10-03: the current WP-0266/WP-0267 browser-choice, three-step YouTube sign-in/verification/recovery wizard and advanced manual cookie fallback formally replace WP-0169's historical three authentication radio buttons. Preserve authentication selection/help intent; root consolidation and free-space requirements remain unchanged. (The wizard and the manual cookie fallback are superseded by VV-0355-POLICY-001 and VV-0355-POLICY-005, operator decision 2026-11-27; root consolidation and free-space requirements remain unchanged.)
- (superseded by VV-0355-POLICY-003, 2026-11-27) Browser-cookie auth, its Firefox default and Firefox-only automated credential validation were removed; no browser is launched, inspected or read for credentials.
- **Localization Studio** Workflow Map buttons grouped into 4 categories (Captions & Translation, Voice & Dubbing, Quality & Review, Advanced) instead of a flat button row.
- **Built-in visual debugger**: deterministic snapshot tool that captures the active worksurface to `governance/snapshots/` for AI orchestrators; supports subfolder and label for organized captures; triggered by Ctrl+Shift+S hotkey or `window.__voxVulgiRequestSnapshot()`.
- Canonical relocation through `library.relocate` requires the exact prior stored path and verified copied-file SHA256. It updates metadata only; preserve source media until independently verifying the new canonical path and bytes. (WP-0336)
- **Headless agent bridge**: localhost-only HTTP server that lets AI agents navigate pages (`POST /agent/navigate`), capture snapshots (`POST /agent/snapshot`), read state (`GET /agent/state`), and check health (`GET /agent/health`) without stealing window focus; port written to `agent_bridge_port.txt` in app data on startup.
- WP-0340 adds explicit Windows POST /agent/snapshot mode:viewport: asynchronous private WebView capture of the current viewport, without a remote-debug port, foreground activation, geometry changes or DOM rasterization fallback. It rejects scroll arguments, bounds one capture and PNG output, and reports busy/unsupported/timeout/errors. Omitted mode retains the legacy snapshot behavior; viewport output does not imply full-scroll coverage or successful hidden/minimized performance until artifact-bound proof.

## 8.1) Stabilization priorities for commercial readiness (2026-03-03)

### 8.1.1 Operator goals and needs

- Localization Studio (Dub/CC) must be the primary, first-visible workspace.
- Localization Studio should include the first ingest step needed to move directly into ASR and dubbing work.
- Navigation must be split into clear top-level windows for ingest/archive/localization work.
- Window switching, Diagnostics entry, and startup must stay responsive (no visible freezing).
- Jobs "Open outputs" actions must reliably open paths without ACL errors.
- Shared download/export roots must persist without temporary "missing folder" states.
- Operators should be able to reveal files or parent folders anywhere the app creates an output or artifact.
- Localization exports must be easy to find, with a predictable default folder map and direct open/reveal actions for both source files and generated deliverables.
- Localization Studio should open as a setup-first workbench: select or drop a source file, choose subtitle and dub target outputs, confirm the Options-linked output folder, optionally include a source copy, then use one Start/Stop control with visible percentage progress.
- When English dubbing is selected, Localization Studio must treat voice-cloning runtime setup as part of the Start workflow. If the local voice-cloning packages are missing, Start queues the one-time setup in plain operator language and the run continues automatically after setup succeeds; operators should not have to discover or manually install voice packs from Diagnostics.
- Successful Localization outputs should be listed as thumbnail rows with direct actions for source file, output folder, subtitle location, dub file, and job/working folder.
- Localization deliverable filenames should keep the source stem and add target markers such as `.source.<ext>` and `.dub-en.mkv`; explicit subtitle-only exports may use `.sub-en.srt` or `.sub-en.vtt` when requested.
- Generic cache/history cleanup must never silently remove Localization Studio deliverables, benchmark/report history, or custom output folders.
- Default preview/download video outputs must be MKV. No new managed single, subscription, provider, direct-HTTP, preview, or export video artifact may finalize as MP4.
- Default archive image outputs should prefer JPEG where practical.
- UX must be fast enough for daily production use before any commercial release.

### 8.1.2 Required top-level window model

- Localization Studio (Dub/CC) - default first-run window and main feature surface.
- Localization Studio ingest block - local import/refresh + source language selection in-context.
- Video Archiver - local ingest + URL ingest + presets/templates + playlist/subscription/folder-map flows.
- Instagram Archiver - dedicated archive workflow with recurring archive targets.
- Image Archive - dedicated archive workflow.
- Options - shared storage roots and global path behavior.
- Jobs/Queue - execution visibility + controls.
- Diagnostics - health/recovery tooling with non-blocking load.
- "Items" must be either clearly defined and renamed or merged into a clearer workspace label.

### 8.1.3 Performance and responsiveness budgets (target)

- Startup: app shell becomes interactable before heavyweight background initialization completes.
- Startup instrumentation: boot timeline markers must identify slow phases in logs/diagnostics.
- Startup UX: show visible loading progress instead of opaque background work.
- Window switching: no multi-second freezes during normal navigation.
- Diagnostics entry: render shell immediately and load sections incrementally with explicit readiness states.
- Heavy external CPU load: the app should degrade gracefully when other software is consuming CPU; long-running work must stay bounded, queued, resumable, and visibly in-progress rather than freezing the shell.
- Contention tolerance: avoid synchronous recompute/refetch/remount loops on pane changes, and keep operator-facing actions responsive even when background jobs or third-party tools are busy.

### 8.1.4 Reliability requirement: shared storage roots

- Global download/export root selection must be stable across startup, updates, and pane switches.
- Choosing a valid existing root must hydrate or index expected folder structure instead of flashing a missing-folder error.

### 8.1.5 Reliability requirement: output path opening

- Queue/Library/Diagnostics open-path actions must work for valid output/artifact paths.
- Blocked/invalid paths must return actionable errors with copy-path fallback.

### 8.1.6 Desktop shell ergonomics requirement

- Corner resizing must have an obvious reachable hitbox.
- Dragging the app should use an explicit shell move affordance or tightly bounded chrome handle so text selection and scrollbars still work inside content areas.
- The explicit move affordance and the minimize/maximize/close controls must stay grouped together in the top-right shell chrome rather than drifting into the content area or opposite side of the window.
- Frameless maximize/fullscreen behavior must align the actual usable native window bounds with the visible app surface; no invisible window region should block interaction with adjacent visible applications.
- Dense per-panel tables should keep their own scroll surface and should keep critical actions visible when horizontal scrolling is required.

### 8.1.7 Installer and uninstall clarity requirement

- Setup/maintenance UI must clearly present:
  - `Update`,
  - `Reinstall (keep preferences and options)`,
  - `Full reinstall`,
  - `Uninstall (keep preferences and options)`,
  - `Full uninstall`.
- `Update` keeps the current installation in place and preserves preferences/options.
- `Reinstall (keep preferences and options)` replaces all installer-managed program files within one CRC-checked installer process while preserving preferences/options; it must not leave continuation dependent on an old uninstaller process.
- `Full reinstall` replaces all installer-managed program files within one CRC-checked installer process and removes preferences/options before writing the replacement installation.
- `Uninstall (keep preferences and options)` removes installed program files only.
- `Full uninstall` removes installed program files plus preferences/options.
- For existing installs, show a short explainer page before maintenance choice so operators see one-line outcomes for each mode and understand the keep-vs-full distinction.
- Installer and uninstall copy must explicitly indicate that preferences/options live under `%APPDATA%\com.voxvulgi.voxvulgi` and are only removed by the full actions.
- Installer maintenance must write a durable phase log under `%LOCALAPPDATA%\voxvulgi_installer_logs\maintenance_latest.log`, and passive verification must be able to select each maintenance action deterministically without UI automation.
- [VV-INSTALL-SCOPE-001] A current-user installer must always install program files under `%LOCALAPPDATA%\VoxVulgi`; it must not inherit, accept, or restore a Program Files target from a legacy machine-wide registration, saved path, or `/D` command-line override.
- [VV-INSTALL-SCOPE-002] When a legacy HKLM VoxVulgi installation exists, the current-user installer must log its version/path as separate migration state, install the current-user application independently, preserve `%APPDATA%\com.voxvulgi.voxvulgi`, and never present an unwritable Program Files overwrite as a valid maintenance action.
- [VV-VERSION-001] Building, repairing, retrying, testing, or packaging a desktop or offline installer must retain the already-assigned product version and must not modify the release changelog.
- [VV-VERSION-002] A semantic-version change is a separate product-release decision that requires explicit operator direction; build and packaging entrypoints must never calculate or apply one automatically.
- [VV-VERSION-003] A release-changelog entry may be added only for an operator-designated release after the exact artifact has passed its required proof gates; failed or intermediate attempts are recorded in build logs or the active work packet, not as releases.

### 8.1.8 Batteries-included installer payload requirement (operator decision 2026-07-31)

- The public/default installer must include every model and dependency required by the complete default localization pipeline: ASR model(s), translation path, diarization pack, source-separation pack, TTS and voice-conversion models with their populated runtime caches (including the Hugging Face cache), portable Python with all pinned wheels, FFmpeg/ffprobe, and every other runtime tool the default path touches.
- First run must be able to complete the full default localization workflow (import -> captions -> translate -> dub -> export) fully offline with zero network downloads.
- Readiness surfaces must never depend on first-run network access for the default path; "ready" must mean the required bytes are already on disk and verified.
- Users may swap models and backends later through in-app surfaces (backend catalog, BYO adapters, model management); swapping is optional and never required for the default experience.
- Non-technical users are the primary persona: no terminal steps, no pip or dependency repair, and no manual model placement may ever be required for the default path.
- Slim or developer installers without the full payload may exist for development purposes only and must not be the public download default.
- Installer size is explicitly not a constraint (operator decision 2026-07-31): the audience is PC users who download videos and are assumed to have disk space for models; do not trade model quality or completeness for payload size.
- Windows distribution architecture (operator correction 2026-08-30): each public full-offline release/update is one UDF ISO named `VoxVulgi_<version>_x64_offline_full.iso` with one root `Install_VoxVulgi.exe`. The installer consumes an explicit already-built core and an already-qualified reusable runtime; packaging must not build, download, install, repair, warm up, upgrade, or mutate either input. Creating/retrying the ISO is not a desktop build and does not change the semantic version or build changelog.
- Windows installer privilege contract (operator correction 2026-08-25): both the Inno root wrapper and embedded NSIS core are current-user `asInvoker` installers. The root wrapper uses `PrivilegesRequired=lowest`; the core uses Tauri `installMode=currentUser`; neither layer may request UAC at startup or after payload extraction. The build must inspect the core PE manifest and reject `requireAdministrator` or `highestAvailable`. Custom self-elevation, a per-machine core, and any elevation prompt are release-blocking defects.
- The public ISO must not require companion `.bin` slices, manual archive extraction, terminal commands, Python/pip setup, or network downloads. Qualified dependency components are content-addressed non-solid archives produced independently from packaging and reused unchanged when their source identity and qualification receipt match.
- The updater carries all dependencies too (operator decision 2026-08-18, delivery shape updated 2026-08-21): the same single-ISO full-offline artifact is used for an existing install and carries the complete dependency payload for its app version. An update must never require network downloads, terminal steps, or manual model/dependency repair to return the default path to a ready state.
- Running the full-offline installer over an existing install performs `Update` maintenance semantics (see 8.1.7): databases, preferences, options, library metadata, secrets, logs, and operator configuration under `%APPDATA%\com.voxvulgi.voxvulgi` are preserved. Replaceable tools, models, Hugging Face cache, voice backends, and Python runtimes live in immutable generations under `%LOCALAPPDATA%\com.voxvulgi.voxvulgi\runtime`; installation verifies a new generation before atomically selecting it and retains the previous selection for rollback. Only explicit full actions remove durable user data.
- The all-dependencies contract includes the desktop shell's WebView2 runtime: the public installer must not depend on a network bootstrapper on machines without WebView2. `tauri.conf.json` must keep `bundle.windows.webviewInstallMode.type = "offlineInstaller"` so the NSIS core embeds the runtime instead of using the network bootstrapper.
- Installer diagnostics and performance are product requirements: every run emits durable latest/timestamped logs on success, failure, or cancellation, covering input identities, archive reuse, extraction/verification/activation, core handoff, expected and observed versions/paths, rollback, failure reason, and terminal outcome. The wrapper fails closed when the core or selected runtime manifest/generation is not proven. Full clean-profile offline install remains a target of at most 30 minutes on the documented reference local-SSD machine; archive microbenchmarks cannot replace that exact-ISO gate.
- Managed-runtime resolution is strict: after a hash-bound `current.json` selects a generation, required dependencies resolve only inside that generation. Missing, incompatible, corrupt, or out-of-root components produce explicit not-ready diagnostics and must not fall back to the repo, current directory, system `PATH`, an operator Python override, automatic downloads, or runtime repair.
- Runtime provenance is visible in the existing Diagnostics surface and agent state without a new card: user-data root, runtime root, runtime mode, generation ID, manifest hash/status, compatibility, and fallback policy.
- Installer, qualification, performance, and app-boundary tests must use explicit disposable roots and must refuse the operator's production APPDATA/LocalAppData roots and aliases.
- This supersedes any earlier treatment of bundled wheels or bundled model weights as optional additions; backlog items WP-0237 (bundle wheels in installer) and WP-0238 (bundled model weights) are elevated from optional to spec-required direction.

### 8.1.9 Minimum-hardware contract and degradation tiers (operator decision 2026-08-01)

- The app must define, detect, and state two runtime tiers for the localization pipeline rather than failing or silently degrading:
  - **Full-quality tier (recommended)**: consumer GPU in the ~8 GB VRAM class (CUDA) plus 32 GB system RAM. Runs the full default stack including GPU ASR, the default LLM translation preset, and neural voice cloning.
  - **CPU-only tier (supported fallback)**: whisper.cpp ASR, a small GGUF translation preset, CPU-capable voice cloning, and CPU separation. Reduced speed and quality are expected and must be stated plainly, not hidden.
- The active tier must be detected at runtime and surfaced in operator language on the Localization Studio and Diagnostics surfaces, including which stages are running in degraded mode and why.
- A missing or unusable GPU must never produce a hard failure on the default path; it must select the CPU tier and say so.
- Every bundled default must have a CPU-tier counterpart in the payload so the CPU tier is also fully offline and requires no downloads.
- Stage backends must be swappable per PRODUCT_SPEC 8.1.8; tier selection sets defaults only and never removes operator choice.

### 8.2 Archiver reliability, provider expansion, and library workspace requirements (operator decision 2026-08-09)

- Panel navigation and job startup must remain responsive against the operator's six-figure library/job history and NAS-backed media roots. UI entry must not synchronously wait for NAS file probes, archive-file recounts, queue-wide aggregation, or full-history title repair.
- Diagnostics must correlate a reported slowdown across UI interaction, frontend long task, Tauri/IPC queue wait, command phase, database query/row work, NAS probe, child-process launch, WebView2 renderer, and host-resource pressure using one incident/span identifier.
- Busy/locked evidence may name active internal database candidates but must label all unproven ownership `external_or_unknown`; it must never infer a lock holder from elapsed time alone.
- Internal traces must use bounded rotation and retention. Long-lived diagnostic learning belongs in compact aggregates; an unbounded JSONL trace is not an acceptable history store.
- Diagnostics must provide bounded normal and incident-capture modes, including operator actions to arm capture for the next job start or panel switch. `vvwatch` remains the sibling out-of-process evidence path and must correlate with the same incident identifiers where practical.
- The bundled downloader runtime must be current, hash-pinned, offline-bundled, and security-reviewed before authenticated provider work ships. Version/capability changes create a new observation epoch rather than silently mixing unlike behavior.
- YouTube protection uses a deterministic, inspectable two-mode controller (normal, cooldown) over operator-set YouTube lane pacing (`youtube_single`, `youtube_recurring`); lane values are authoritative and are never merged with a preset floor or overlaid by a stricter runtime value. WP-0321 S4 (operator authorized 2026-09-23) replaced the prior corroborated cautious/conservative/hold ladder with this two-mode design.
- One classified YouTube block (429, or a bot-check page that is not a saved-cookie rejection) is sufficient to enter cooldown for the sign-in identity; the block is shared across downloads and subscription checks (stored once per identity). Authentication, PO-token/capability, network, storage, and content-unavailable failures are distinct and never drive cooldown.
- Automatic protection must expose current mode, cooldown attempt count, next test-download time, the first-wait/longest-wait cooldown settings, and manual `Retry now` / `Return to normal` actions. Raw outcome retention is bounded; durable rollups and transition history may grow over time.
- YouTube PO-token provider capability is a separate readiness state from pacing. A missing/failed PO-token capability must not be misrepresented as a bandwidth or concurrency problem.
- Canonical provider metadata is keyed by service plus media ID and records remote title, uploader/channel, source URL, published time, thumbnail reference, provider/runtime version, provenance, and observation time independently from job attempts and filename-derived library titles.
- [WP0340-METADATA-DISCOVERY-001] Flat enumeration validates all discovery metadata before persistence and yields writer admission between bounded atomic chunks. A later failure may retain completed discovery chunks but must report failure without returning successful enumeration entries or publishing refresh success; the public metadata batch API remains atomic for its entire input.
- Display-title precedence is operator override, canonical remote title, imported/file title, then a stable provider/ID fallback. Missing, placeholder, or encoding-damaged titles may be repaired, but operator-authored titles must never be overwritten automatically.
- Structured downloader output must be parsed through an explicit UTF-8/JSON contract rather than delimiter parsing that can corrupt multilingual titles.
- Options must provide module-scoped subnavigation for General, Localization Studio, Video Archiver, Instagram Archiver, TikTok Archiver, Image Archive, Media Library, Jobs/Queue, and Diagnostics. Narrow layouts use a compact accessible selector/rail rather than overflowing horizontal tabs.
- One typed settings registry must identify each setting's owning module, type, validation, default, persisted value, effective value, temporary policy overlay, reset behavior, and diagnostic test path. Existing persisted keys remain compatible unless a governed migration says otherwise.
- YouTube, Instagram, and TikTok subscription managers must share one accessible, bounded master-detail workspace while preserving provider-specific capabilities. Search, status, group, sort, refresh, last result, next check, queued/running state, and hold reason stay visible without placing optional group management before the source list.
- Instagram Archiver must support working single-post/reel ingest and recurring profile archive behavior through a provider adapter. The app must persist last attempt, last success, classified failure, provider/runtime version, cursor/checkpoint, next retry, and hold reason; repeated upstream/auth failures must not loop indefinitely.
- TikTok Archiver must support single-video ingest and recurring profile/channel downloads with canonical TikTok IDs, durable incremental state, provider-specific session/settings, dedupe, job lineage, and the shared subscription workspace. YouTube pacing thresholds must not be copied to TikTok without provider evidence.
- Media Library remains the canonical product name and must integrate YouTube, Instagram, TikTok, Image Archive, Localization, and local/imported media without splitting imported and current items into different product libraries.
- Media Library primary tabs are All, Videos, Images, Audio, and Favorites. Provider, availability, lifecycle, source/subscription, date, and sort are compact dropdown filters applied by the backend to the canonical full set before pagination.
- Favorites are additive metadata keyed by canonical library item ID. Missing, unreachable, deleted, or moved media must not silently remove favorite state or source metadata.
- Media Library search covers canonical remote title, operator/file title, uploader/channel, provider ID, source URL/reference, and tags through an indexed full-set query. Search, counts, selection, and bulk actions must never operate only on the rendered page unless explicitly labeled `loaded`.
- During a query change, previous results may remain visible for reference while selection and actions wait for the current query. Only a confirmed empty result displays zero. A result whose display title does not contain the query should identify the canonical field that matched when known.
- Media Library is list-first with an optional bounded grid view, one compact toolbar, saved views where implemented, and a detail drawer for paths/provenance/activity. New card stacks are forbidden; large paths and technical provenance do not dominate the primary row.
- Saved views preserve search, filters, sort, and layout. The detail drawer exposes file preview and supported actions for the selected item while retaining the result list position. File availability is the last non-invalidated check, separate from deletion status, and browsing does not probe storage.

## 9) Top 20 ROI backlog (next additions)

Current direction keeps baseline values intact; these are explicitly deferred/planned features.

Note (2026-04-08): WP-0161 through WP-0182 move several ROI items from backlog to implementation:
- ROI-12 (Batch processing rules): batch-on-import toggles surfaced in Localization Studio home (WP-0174).
- ROI-16 (Derived output browser): exists; sticky quick-actions bar improves discoverability (WP-0178).
- Undo/redo (WP-0175), drag-and-drop import (WP-0176), keyboard shortcuts (WP-0173), and in-context help system (WP-0172) now implemented.
- Remaining ROI items below are still deferred/planned.

ROI-01. One-click Phase 2 Packs installer UI (no consent gate), progress, and disk impact estimates.  
ROI-02. Portable Python distribution option so system Python is not required.  
ROI-03. Neural TTS baseline (commercial-friendly default) to replace system TTS preview.  
ROI-04. Voice-preserving dubbing backend (OpenVoice/CosyVoice) with per-speaker mapping UI.  
ROI-05. Single-pass audio mixer (replace iterative overlay) with ducking + loudness normalization.  
ROI-06. Speaker label UI for rename/merge/split and propagation across tracks.  
ROI-07. In-app audio preview player for stems/dub outputs with A/B comparison.  
ROI-08. Timing-fit tools for dub outputs (time-stretch alignment to segment windows).  
ROI-09. Subtitle-to-dub QC report (CPS/line length, timing mismatch, overlaps, untranslated coverage).  
ROI-10. Optional vocal cleanup (noise reduction and de-reverb) as an explicit-install pipeline option.  
ROI-11. Mux options: keep original audio as extra track, container choice, language metadata tags.  
ROI-12. Batch processing rules on import (auto ASR/auto translate/auto dub preview).  
ROI-13. Better separation backend option when license/model fit is favorable.  
ROI-14. Better diarization backend option (BYO gated models) for power users, off by default.  
ROI-15. Pack/model integrity with pinned versions and hash verification for reproducible installs.  
ROI-16. Derived output browser showing per-item artifacts timeline, reveal/open log, rerun.  
ROI-17. Export pack (audio + subtitles + muxed video + provenance manifest) as a single zip.  
ROI-18. Performance tiering (CPU baseline vs GPU) with recommended settings and runtime checks.  
ROI-19. Crash-safe resumable external steps with checkpoint and clear resume behavior.  
ROI-20. Licensing/attribution report for all installed packs and models.
ROI-21. Safe Mode startup (no auto-refresh; minimal background work; export-first recovery).  
ROI-22. Thumbnail disk cache + Library virtualization + bounded cache eviction (LRU).  
ROI-23. Subscription groups/tags + failure backoff so large subscription sets remain manageable.  
ROI-24. Output folder/file templates + reusable downloader presets (“Smart Mode”-like).  
ROI-25. Migration hardening: scan existing download folders to seed dedupe archives + optional index-only library import.

## 10) Locked-in answers (from operator)

1) Platform: cross-platform.
2) AI runtime: local-first by default; optional cloud providers only with explicit user opt-in and clear disclosure.
3) Primary differentiator: voice-preserving dubbing (multi-speaker) + background preservation, focused on Korean/Japanese -> English.
4) Include downloading for educational use.

## WP-0230b voice-package transfer progress

- [VV-0230B-PRODUCT-001] Diagnostics and the existing first-run voice-package setup consume the same real pip/model transfer feed, showing readable downloaded size, known total, measured speed and remaining-current-transfer ETA.
- [VV-0230B-PRODUCT-002] Unknown totals remain indeterminate; unsupported measurement, stale rate and missing telemetry are explicit. Cache reuse, preparation and transfer completion must not invent download progress or declare installation complete.
- [VV-0230B-PRODUCT-003] Preserve canonical installation status, original job/attempt/step identity, supported-plan counts, previous history and existing installation/recovery workflows; introduce no new setup route or card.

## WP-0317 user manual and quiet agent operation

Options includes a searchable User manual covering normal workflows, quiet startup, navigation, visual inspection, semantic interactions, backend tools, availability, failures and recovery. The app publishes the same catalog through its localhost bridge. Agents use product-owned controls without raising windows or simulating desktop input. Exact download restart preserves records and destination choices, applies current pacing, and reports replacement lineage for independent verification. Computer Use remains a last resort requiring operator authorization.

## WP-0318 Jobs and archivers operator workflow

Jobs and all archivers use a shared title-first activity list with canonical paging, running attempts first, clear waiting/failed/finished states, per-attempt actions and expandable live activity. Scheduler configuration, grouped history and maintenance remain available on demand. Transfer progress uses reported bytes and remains indeterminate without a known total; transfer completion is distinct from saved-output completion. Downloaders publish available titles before transfer ends. Existing subscriptions and media are preserved. Image Archive must explicitly disclose that recurring image subscriptions are unavailable until a real implementation exists. Localization Studio is outside this redesign.

## Archive quality and subscription recovery (WP-0319)

- [VV-0319-POLICY-001] Managed video downloads use best available container-neutral video/audio without saved codec or resolution caps; new, queued and retried jobs use the same execution policy.
- [VV-0319-POLICY-002] MKV outputs embed available original-language and English subtitles, preferring authored captions and using automatic/source-provided English translations when needed; report missing tracks and preserve truthful language/title metadata.
- [VV-0319-POLICY-003] Preserve bounded selection/warning receipts; reject incomplete YouTube progressive-only fallback and missing selected tracks before publication. Show actual resolution and caption outcome.
- [VV-0319-POLICY-004] The exact subscription path template dot means no extra grouping; parent traversal/rooted templates remain invalid. Recovery covers the canonical eligible failed set, preserving originals, destinations and replacement lineage.

- [VV-0319-POLICY-005] Explicit `--agent-background` startup uses production data and normal background work with a minimized nonactivated window; isolated `--agent-headless` remains separate and the flags are mutually exclusive.
- [VV-0319-POLICY-006] Atomic video publication supports extended-length Windows and UNC paths while refusing to replace existing destinations.
- [VV-0319-POLICY-007] Quality/subtitle selection before transfer is preparation, never reported as final media muxing.

- [VV-0319-POLICY-008] An explicit controlled retry may advance the current download cooldown probe no earlier than five minutes after the latest outcome; retain cooldown mode, exclusive canary lease, pacing, quality validation and history, and never clear other holds. Expose the same action in Options and the authenticated agent command catalog.

- [VV-0319-POLICY-009] YouTube automatic translated captions receive a minimum 60-second subtitle-request wait; do not apply this additional wait to selections containing only original/manual captions. Preserve the configured browser session and original failure instead of silently retrying anonymously. (VV-0355-POLICY-002, 2026-11-27: the configured session is the saved sign-in-window session; no browser session exists.)

- [VV-0320-POLICY-001] Video, Instagram, and TikTok archivers expose two pacing lanes with separate Options values: single item and recurring subscription, each carrying wait-between-downloads, a random extra wait (jitter), request delay, fragment concurrency, and an optional bandwidth cap. YouTube lane values (`youtube_single`, `youtube_recurring`) are authoritative: they are never merged with a preset floor or overridden by a runtime overlay. Image archive and Localization Studio remain single-lane. (WP-0321 S4, operator authorized 2026-09-23, superseding the prior floor-merge wording.)
- [VV-0320-POLICY-002] One YouTube block (429, or a bot-check page that is not a saved-cookie rejection) enters cooldown for the sign-in identity; the cooldown is shared by downloads and subscription checks (one block state per identity, not per operation or lane). The first wait doubles after each failed automatic test download up to the longest wait; a successful test or manual return-to-normal resets the escalation to normal. (WP-0321 S4, operator authorized 2026-09-23, superseding the prior per-operation cautious/conservative/hold ladder.)
- [VV-0320-POLICY-003] Wherever queued work is shown as waiting, the Video Archiver and Jobs surfaces must show the gate state, its plain reason, the next automatic attempt time, the cooldown attempt number, and the `Retry now` and `Return to normal` actions; "waiting for the scheduler" without a reason is not acceptable. (WP-0321 S4: drop "hold" as a gate state — the gate is ready, waiting, or held by a named reason under the two-mode design.)
- [VV-0320-POLICY-004] Diagnostics must render unprobed state as "checking…", never as "not installed" or "not ready"; tool probes are time-bounded and cached, and Refresh re-probes.
- [VV-0320-POLICY-005] A downloader timeout is classified `download_stalled`, distinct from network failures, and the raw last error message is visible next to the classified label.
- [VV-0320-POLICY-006] Finished job history is purgeable backup-first (dry-run preview, database backup before the first delete, rows before files, localization jobs and queued/running rows excluded) and may be pruned automatically by a `terminal_job_retention_days` setting that is off by default (0) and opt-in through Options; when enabled, the first automatic run happens no earlier than 24 h after app start and never at startup. Subscriptions, library rows, and archive tracking are never touched by history purges.

- [VV-0321-POLICY-001] A direct video download keeps one durable job row per downloaded video/target for the life of that video's download history. Retrying or re-queueing that same video reopens the existing row in place (same job id, `attempt_no` increments) instead of inserting a new job row; the last five attempts are kept as bounded history for inspection. Other job types (localization, refresh, import, image) are unchanged and keep insert-and-link retry semantics with `retry_of_job_id`/`retry_replacement_job_id`. (WP-0321 S6, operator authorized 2026-09-23.)

- [VV-0340-POLICY-STARTUP-STORAGE-001] Startup paints its responsive bootstrap before probing legacy UI preference storage, preserves the stored desktop font scale before mounting the main app, and must measure any remaining synchronous storage task rather than claim it was eliminated by deferral.

- [VV-0340-SPEC-PREFLIGHT-BATCH-001] Subscription checks use bounded cancellation-aware preflight chunks, preserve legacy identity and existing media decisions, and stop at the next admission boundary during shutdown without reporting partial enumeration as a completed check.
