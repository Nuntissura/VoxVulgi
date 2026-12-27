---
file_id: wp-0368-sourcebook-first-dig-refinement
file_kind: refinement
updated_at: 2026-12-26
status: draft_ahead
---

<topic id="summer-first">

<a id="summer-first"></a>

## 2026-12-26 amendment

Scheduled walks follow the Summer trial and S4. Reuse WP-0373 live controls, WP-0374 site knowledge and WP-0376 events. Preserve the authorized Spike 11 control-page check and site selection.

Current scope takes precedence over earlier scheduling and duplicated tool ownership. VV-0373-POLICY-007 retires robots work throughout older drafts. Keep all other proof and consent gates.

**Failure check**  Resume a paginated walk after a wait. Compare visit evidence and hashes against a manual pass. No second switch or duplicate capture.

</topic>

<topic id="scope" wp="WP-0368" status="draft_ahead" summary="What the packet does and why">

# Scope

Packet 12 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery row 12: "First dig: one site, lister, walks, settle call, manual-action fix, summary line | Three untouched slices; a 429 wait refuses every manual action; live canary after question 1 and spike 11 | 7, 11"). Contract: `WP-0368_SOURCEBOOK_FIRST_DIG_v1.json`.

Written ahead on 2026-12-12 at 9687f5c on the operator's request ("write the wps first so we do not forget and other agents can pick up our work if needed"). Nothing here is lead-confirmed (it was reviewed independently twice: review-1 and review-2); the contract's `start_checklist` runs first.

What the packet does, for a reader with no context:

- Until now Sourcebook only reads what VoxVulgi already downloads (linked YouTube, Instagram and TikTok subscriptions) plus old scrape jobs. Packet 11 built, on fixture hosts only, a safe way to fetch pictures from public sites: one paced, guarded HTTP client (`voxvulgi_gates`), a crash-safe capture sequence, and a startup repair.
- Packet 12 makes VoxVulgi read **one real public site by itself**, slowly: a shipped site profile plus a lister reads the site's listing for one subject, page by page, in slices (one image job each, 200 pages or 10 minutes), until the listing ends.
- The **clock** is the existing 60-second image-source scan: it starts a slice every 5 minutes while a walk is unfinished and again 7 days after a clean end. A **settle call** (outside the engine's write lock) records how each slice ended, keeps the cursor, and updates colours.
- **Colours** on the calendar start counting these site walks: an event turns green "Dug" when every reachable source was read back past its day.
- **Manual actions honour waits**: Dig deeper, re-walk and the Image Archive "Check now" skip only the interval, never a pause or a site's wait.
- **Waiting** and **Dig deeper** appear on events; a **summary line** of new finds tops the Calendar.
- Spike 11 (robots file and one control page per candidate site, from home, on the operator's go) runs at the start, before any microtask, and settles which site comes first and how its robots file is read.
- Live fetching stays off in the delivered build until a one-slice live canary passes and the operator enables the site from the window; approving a site is window-only on the installed app.

</topic>

<topic id="current-state" wp="WP-0368" summary="Code facts read at 9687f5c (re-verify at start)">

# Current state at 9687f5c

- Manual admission: `product/engine/src/surreal_trial_images.rs` `image_refresh_allowed` (:264-275) returns `true` for `Manual` first; `enqueue_image_subscription` (:287-291) skips pause, next-allowed time, interval and the due test together for Manual. `image_subscription_due` (:387-392) is where an interval-only skip splits. Callers: `surreal_trial_workers.rs:468-486`, `surreal_parity_installed_sources.rs:569-592`, Tauri `image_subscriptions_queue_one/_due` (`surreal_desktop_mode.rs:1409-1423`), buttons in `desktop/src/components/archiver/ImageSubscriptions.tsx` (:130, :171, :200, :208, :221). WP-0367 did not change these lines.
- Scan: `IMAGE_SUBSCRIPTION_SCAN_INTERVAL` 60 s (`surreal_trial_workers.rs:28`), `run_worker` :745-797 calls `schedule_desktop_image_subscriptions`, which reads only `image_subscription`. Nothing schedules `sb_image_source`.
- `sb_image_source` (gates schema) holds `source_id` (64 hex of the URL), `source_url`, `max_pages`, `state:'active'`, `last_job_id`, `last_queued_at_ms`, `last_attempt_at_ms`; 500-row cap in SQL. No next time, pause, cursor or end.
- Crawler (`image_batch.rs`, 2,618 lines): pages go through the fetch port; `end_reason` is set only for stops; a normal end has none; no time slice, no link-pair entry, no page-text handover.
- `voxvulgi_gates` (912 of 1,700 lines): fixture-only address policy (`names:false, public:false`), `LIVE_OFF`; `fetch.start` refused unless headless (`voxvulgi_sourcebook_host/src/fetch.rs:90`); no robots handling anywhere (gates, rss, hsscrap).
- Colours: `voxvulgi_walks/src/cells.rs:232` calls `first_match(.., false)`, the `false` being `fetchable_link_left` (parameter declared at `voxvulgi_annotations/src/depth.rs:110`); depth's `action` and `waiting` are null at `voxvulgi_walks/src/reads.rs:44-48`; `sb_walk` keys `<source_key>.<slot>` with slots last/clean; `sb_source.source_key` is 32 hex of SHA-256 of the profile link (`voxvulgi_subjects/src/profile.rs:28`).
- Size pins (`voxvulgi_kernel/tests/workspace_rules.rs`): host 4,434 of 4,450 lines; 15 crates; per-crate 5,000; gates 1,700; ureq `>=3.2.0,<3.3.0` only in gates.
- Frontend: `CalendarTab.tsx` top area :403-418 (summary line slot); no Dig deeper or Waiting; a WP-0363 source test bans those words outside one manual sentence.
- Manual: 43 topics; Sourcebook topics 34-43 (1-based; indexes 33-42), order pinned by `wp0367Manual.test.ts` and `wp0366Manual.test.ts`.
- Asset repository clone at 513b686 on branch `codex/handpick` (not the canonical branch; start step S12-7 re-reads these facts there); rss at top level `rss/` with async `ProviderPort` and exact pins (serde_json =1.0.151, scraper =0.29.0) that differ from VoxVulgi's locks (1.0.149, 0.24.0).

</topic>

<topic id="research" wp="WP-0368" summary="Research basis: sources, patterns, reuse, rejected options, selected approach, risks, validation">

# Research basis (checked 2026-12-12)

Sources checked:

- MediaWiki Action API: `API:Categorymembers` (cmlimit 1-500 anonymous; miser mode can return short or empty pages with `continue` present, so page until `continue` is absent), `API:Imageinfo` (`iiprop=url|size|sha1|mime|timestamp`; `extmetadata` expensive; `iiurlwidth` at most 50 scaled urls per request), `API:Allimages` (`aisha1` reverse lookup), `Help:Searching` (`haswbstatement:P180=Q<id>`, verified anonymous; offset cap around 10,000 UNVERIFIED).
- Commons SPARQL (WCQS): OAuth-only, beta, weekly downtime (`Commons:SPARQL_query_service`, T297995, T386638): rejected for anonymous use.
- Wikimedia Foundation User-Agent policy (edited 2026-03-27): contact required; generic agents may get 403.
- `API:Etiquette` (2026-05-13): serial requests, gzip, `maxlag`, back off on `ratelimited`.
- `Wikimedia_APIs/Rate_limits` (2026-11-08, experimental): 10/min for unidentified clients, 200/min for compliant unauthenticated bots; 429/503 with `Retry-After`, else wait 5 s or back off.
- wikitech `Robot_policy` (2026-03-16): Action API one request at a time, under 5/s; upload.wikimedia.org at most 2 at once and 25 Mbps; honour robots.txt and 429.
- Thumbnail steps (`Common_thumbnail_sizes`, `$wgThumbnailSteps`, Tech News 2025/16, T402792): non-standard widths rate-limited (re-enabled 2026-02).
- Wikimedia bandwidth op-ed (Signpost 2025-04-09): bots 65% of expensive traffic; expect enforcement.
- RFC 9309 (Robots Exclusion Protocol) for the robots parser.
- Asset repository at 513b686: rss-contracts `ProviderPort` (async), `AcquisitionState::{VerifiedEmpty, Partial}`; hsscrap `normalize_url`, `resolve_identity`; `assets/address-guard`, `assets/host-pacing-gate` (WP-0367).
- Spec and plan: VV-0356, VV-0363, VV-0367 rules listed in the contract.

Patterns found: API listings paged by opaque continuation; content hash per file before download (Commons sha1); newest-first order (`gcmsort=timestamp`) so "new" walks can stop at the first known item; `maxlag` and `Retry-After` as the site's own wait; serial requests.

Reuse: the WP-0367 client, gate, guard, capture sequence and repair unchanged; the WP-0363 walks and cells; the WP-0361 source-key rule; the WP-0362 placement rule; the existing 60-second scan as the clock; rss end-state words (VerifiedEmpty/Partial) map to the plan's ends if the lister owner adopts them (WP-0367 open decision 8 left E21 to this packet).

Rejected: WCQS (needs login); building thumbnail urls by hand; a new timer thread (spike 10 asks for the smallest new tick); an async lister inside gates (no tokio by rule).

Selected approach: pure listers and robots parser (no HTTP) behind the gates client; Commons first with the category listing via `generator=categorymembers` plus `imageinfo`; sha1-before-download; settle outside the write lock; manual-admission fix in the shared engine function.

Risks and mitigations: the refinement's red-team topic.

Validation plan: the contract's proofs P01-P33; fixture site first; spike 11 and the canary on the operator's go.

</topic>

<topic id="scope-edges" wp="WP-0368" summary="Scope edges and non-goals">

# Scope edges

In: one site profile; listers and robots; site sources; clock; settle; walk ends; colours from site walks; manual-action fix; Waiting; Dig deeper; summary line; live switch for site profiles; restore of fetch rows; spike 10, spike 11, canary.

Out (later packets): the New tab, notifications, Pause all (13); more sites and hand-ins, the operator's tick per site for hand-ins, "I found one you missed" (14); agent tasks, proposed sources, test reads (15); "Mentioned, not listed" from fetched pages (open decision 11); X, Weibo, sign-in, search engines (not in version one); `sb_publication` (open decision 7).

Never: a request to a site before the operator's go for spike 11 and the canary; working around a refusal; changing the client name after a refusal; touching the operator's subscription or image-source rows.

</topic>

<topic id="microtask-plan" wp="WP-0368" summary="Microtasks, order and gates">

# Microtask plan

| MT | Owns | Starts |
|---|---|---|
| MT-00 | spike 11 from home (start step S12-0) | after open decision 1 and the operator's go; before every other microtask |
| MT-01 | listers and robots (owner per open decision 2) | after lead-confirm and MT-00's record |
| MT-02 | kernel trait additions; engine hooks | after lead-confirm |
| MT-03 | dig crate (open decision 3): site sources, clock, settle, summary, commands, restore lines | MT-01/MT-02 stubs |
| MT-04 | walks and depth | MT-03 stubs |
| MT-05 | host, gates live policy, src-tauri, workspace rules | MT-02 and MT-03 done |
| MT-06 | frontend and manual | MT-03 command stubs |
| MT-07 | spec S0, fixtures, build, hidden proofs P01-P25 and P28-P33 | S0 with lead-confirm; S1 after MT-01 to MT-06 |
| MT-08 | live canary; the operator enables the site from the window | after MT-07 S3, on the operator's go |

</topic>

<topic id="red-team" wp="WP-0368" summary="Red team: risks, failure scenarios and minimum controls">

# Red team

| Risk or failure | Minimum control (acceptance) |
|---|---|
| The home connection is blocked by a site that sees automated traffic | one request in flight per host, 2 s pace, stop on first refusal, wait doubling to a day, site's own wait wins; manual actions honour waits (A10); spike 11 at most 10 requests per site (A27); canary at most 50 (A28) |
| Wikimedia refuses or slows a generic client | client name with a contact chosen by the operator (open decision 1); `maxlag`; `Retry-After` honoured (A07 blocked) |
| A short or empty API page read as the end | end only when `continue` is absent (A02) |
| A blocked walk shown as an empty one, turning events grey or green wrongly | blocked is never empty (A07); colours only from clean ends (A12) |
| Settle deadlocks with operator saves | settle outside the write lock; lock-order assertion (A08) |
| A crash between job end and settle loses the cursor | settle pending jobs at the next tick; idempotent by job id (A08) |
| Older build runs a Sourcebook slice as an ordinary image batch after rollback, or the operator's "Retry selected failed downloads" reopens it | job lane that build never claims, proven with the 71bd8eb artifact (A18) |
| The operator's own image subscriptions change behaviour unexpectedly | open decision 5 before start; Due and Scheduled unchanged; tests before and after (A10); operator rows byte-identical (A19) |
| Live switch opens private addresses or fixture origins on the installed profile | live only for site-profile slices; DNS-rebinding test; fixture origins isolated-only (A16) |
| Commons has almost nothing of the first subject | spike 11 counts items per site; open decision 4 picks the site |
| Robots file disallows the API path | open decision 9, settled from spike 11 before MT-01 |
| The delivered build reads a live site before the canary passed | live enablement per site, window-only, after the canary record (A31) |
| An agent holding the full bridge token approves a site | consent window-only on installed profiles for every bridge caller (A32) |
| The New tab says 'closed' or the summary counts waits that are only host pauses | Waiting kinds defined here (A33): a 429 wait is 'next try', not Waiting |
| Typed-string coercion stores a query or cursor as a date or record | '~' guard or WP-0372 fix; round-trip test (A21) |
| Host crate over its line limit | new crate (open decision 3) |
| Listers built where VoxVulgi's locks cannot consume them | open decision 2 before start |
| Notification or window raised during hidden proofs | hidden runs only; trace and listing checks (A05, every packet) |

</topic>

<topic id="spec-plan" wp="WP-0368" summary="Spec rules to write at start (additions only)">

# Spec plan

PRODUCT_SPEC.md, a "Sourcebook packet 12 (WP-0368)" section with VV-0368-POLICY-nnn rules for: site profiles and the operator's yes per site; walks, slices and their five ends; the clock and the no-run conditions; manual actions honour waits (operator rows per open decision 5); Waiting, Dig deeper, the summary line wording; live fetching only for site profiles; the client name decided; what spike 11 and the canary may send.

TECHNICAL_DESIGN.md, VV-0368-TD-nnn rules for: the lister and robots owner and signatures; `sb_image_source` new fields; the `sb_source` mirror row and key; engine hooks and budgets; the settle call and its lock rules; the job lane; the live address policy; restore of fetch rows; the crate and size decisions; amendments to VV-0367-TD-025, -036, -044, -047, VV-0363-POLICY-024 and the plan's VV-0356-TD-008 table list.

</topic>

<topic id="review-1" wp="WP-0368" summary="Independent review 1 and how it was applied">

# Review 1 (2026-12-12)

Independent adversarial review of all five drafts: WP-0368 FAIL (3 blockers, 11 major, minors). Applied as contract decision `D-2026-12-12-wp0368-review-1`: spike 11 moved to the start (MT-00) so open decisions 4 and 9 are settled before any lister work; live fetching off by default with per-site enablement after the canary; consent window-only on installed profiles; A10 rewritten (interval-only skip for Manual admissions; Check due sources unchanged; a new refusal sentence); A05 seeding sequence; slices of 200 pages; spike 11's '5 pictures' rule; thoroughness levels defined; owners for book and placement calls; open decisions 13 (E21 licence), 14 (Referer), 15 (crate sizes); rollback proven against the builds before 71bd8eb; Waiting kinds of packet 12; one consent record per site; corrected colour seam; disk stop. Not rechecked yet: the recheck is part of the start checklist (C8).

</topic>

<topic id="review-2" wp="WP-0368" summary="Recheck of review 1 and how it was applied">

# Review 2 (recheck, 2026-12-12)

Recheck FAIL (4 major, minors), applied as `D-2026-12-12-wp0368-review-2`: the rollback proof names the builds before 71bd8eb everywhere; the isolated live-proof flag is the only exception to per-domain live enablement, so the canary can run; A31 is proven on an isolated profile with a consented, not-enabled fixture site; window-only controls carry no agent ids on installed profiles (no ui_action route); consent is keyed by registrable domain (Commons is wikimedia.org). Slice wording, P09, MT-08 files and the proof range corrected.

</topic>
