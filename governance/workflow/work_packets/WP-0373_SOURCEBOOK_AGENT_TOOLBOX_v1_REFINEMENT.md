---
file_id: wp-0373-sourcebook-agent-toolbox-v1-refinement
file_kind: refinement
updated_at: 2026-12-26
wp: WP-0373
---

<topic id="summer-first">

<a id="summer-first"></a>

## 2026-12-26 amendment

[VV-SB-POLICY-009] Agents choose and research public sites, including the canary. Start from the shared catalog of dates and sources. For each appearance pursue every known in-scope URL, account and platform, recording new leads and resumable gaps across runs. One successful source, account or provider never completes a date.

The operator requests the autonomous public Summer job once. MT-09 includes provisioning, timeline creation, adjacent source reuse, capture, review and restart. Keep MT-06, MT-07 and full MT-08 for packet closure.

[VV-SB-POLICY-010] Agents build the public timeline from predebut through today, including group and personal public posts. Start each date with known subjects, group and adjacent project sources, then expand through native queries, photographers, reposts and galleries. Keep independent credit per job and per criterion. Revisit open dates and record the next lead even after meeting a quota. The operator inspects sources, work and images, corrects assignments and can pause or stop.

Current scope takes precedence over earlier scheduling and duplicated tool ownership. VV-0373-POLICY-007 retires robots work throughout older drafts. Keep all other proof and consent gates.

**Failure check**  Read back one reviewed original, its links and open gaps after restart. Replay the same input with zero new files or accepted counts.

## Evidence and risk

Job 0002 TASK_RECORD.md lines 993-998 distinguishes 3,006 revalidated photos from 12,152 ledger entries. Use job 0007 start_here, requirements, rules and state over the earlier build_spec_v0029.py template. The historic target is job data. Review by hash prevents credit for rows alone. Use Gallery for manual review or explicit Facial decisions. Do not wait for automatic recognition.

[Brave image search](https://api-dashboard.search.brave.com/app/documentation/image-search/query) has market and language defaults. Set supported values explicitly and retain the actual values used. A provider result cap never proves that a source was searched through. [gallery-dl job handling](https://raw.githubusercontent.com/mikf/gallery-dl/master/gallery_dl/job.py) separates traversal and duplicate handling. Keep both in the existing gated tools. Test two languages returning the same bytes and a new original only on the next page.

The hold regression and pacing 0.2.0 adoption are proven in the WP summary. Pilot 1ad5271e2b89 used privileged seeds. A33 now requires seat-only creation after launch. The operator's autonomous job request includes the initial A21 check and A32 continuation for Summer only.

Research and red team. Job 0006 v00.20 separates primary credit from video frames and resumes multilingual work across agents. [Scrapy persistence](https://docs.scrapy.org/en/latest/topics/jobs.html) supports retaining pending work across restarts. Reuse sb_branch and the existing archive instead of adding a scheduler or database. [Tauri capabilities](https://v2.tauri.app/security/capabilities/) support keeping permissions narrow. Reuse the installed seat service, reject administrative HTTP provisioning and test disabled seats, explicit off, duplicate subjects and event collisions. A local launch is accessible to other programs under this Windows account. Never take launch instructions from site data.

</topic>

<topic id="scope" wp="WP-0373" status="draft" summary="What the packet does and why">

# Scope

**Why.** The operator tasks agents to find pictures of K-pop idols (later brands). Two failures repeated across four old jobs: agents stopped at the first hit, and agents wrote the same tools again and again (212 scripts, `governance/research/sourcing_manager_planning_20261203/context/07_older_jobs_tool_census.md`). Packets 0 to 11 built the books (gallery, subjects, calendar, colours, safety copy, a paced fetch client on fixtures) but gave agents two read commands and nothing to work with. Operator decision D-2026-12-14-sourcing-first puts the tools first.

**What.** Agents call VoxVulgi through `vv` with their seat. VoxVulgi does every request itself, paced per site, and records it. Tools:

1. **Know.** List a subject's sources and the known sites; add a source.
2. **Read a page.** VoxVulgi fetches one page and returns its picture links (full-size link where a rule gives one) and its outbound links.
3. **Get pictures.** VoxVulgi downloads picture links through the packet 11 capture sequence: duplicate check by content, where it came from, into the subject's book.
4. **Search.** Pictures through official search services with the operator's key; videos through the packaged yt-dlp's search.
5. **Dig ledger.** Every call is recorded per subject, event and branch. An agent closes a branch with one of the operator's own end states, and VoxVulgi refuses a "nothing new" that its own counts do not support. One read lists what is still open.

**Not in this packet.** Structured site rules and their seeding (WP-0374). Stills from videos (WP-0375). Career phase, brand-event kind and event suggestions (WP-0376). VoxVulgi walking a whole site by itself and the colours of that (WP-0368). The New tab and the notification (WP-0369). X, Weibo and the image servers of YouTube, Instagram and TikTok stay refused (VV-0367-POLICY-017).

**Edges.** One page per `page.read` call; no crawl. Agents never write `sb_item`; they ask and VoxVulgi captures. Sorting and identity checks stay in Facial (R2). No GPU. File names stay scrape ids.

</topic>

<topic id="operator-request" wp="WP-0373" summary="The operator's words this packet answers">

# Operator request (2026-12-14)

- "agents never dug deep enough in search tools and websites to uncover more sources and images. i wanted to create some kind of tooling for it inside vox vulgi."
- "then we track all sources down. and dont stop at the first hit. we dig exhaustively. if vv records all sources it could help other agents doing other scraping to visit those sites too."
- "i also saw agents building the same tools over and over again"
- "Yes, reorder" (to: reorder the remaining work so the sourcing tools come first).

Earlier, same request in the planning brief: R1, R3, R5, R12, R13, R22 (`context/00_team_brief.md`).

The operator's own digging rule, reused as the ledger's vocabulary (`D:\Projects\Image_sourcing\lora_avatar_test_0007\image_sourcing_growth_first_event_scrape_template.md`, "Source-Family Exhaustion"): no event, date or source account is searched until every known branch reached one of: reviewed candidates yielded; imported candidates yielded; duplicate-saturated; wrong identity, wrong subject or noisy; thumbnail, proxy or derivative only; blocked by platform, tool or access; no new candidate after concrete probing. "One search engine, one source page, one broad query ... is not event exhaustion."

</topic>

<topic id="research" wp="WP-0373" summary="Research basis">

# Research basis

MT-08 A23. The prior generated NSIS script packaged only desktop.exe. Build vv in the same governed cache and include the sibling explicitly via [NSIS preprocessor](https://nsis.sourceforge.io/Docs/Chapter5.html) and File. Check the generated installer and published CLI. No payload rebuild.

MT-06/07 implementation check. [Naver](https://developers.naver.com/docs/serviceapi/search/image/image.md) supports start/display. Keep missing source pages unknown. [Brave](https://api-dashboard.search.brave.com/api-reference/images/image_search) supports language and country without an offset. Refuse unavailable pages. Reuse the existing host gate and [yt-dlp flat search](https://github.com/yt-dlp/yt-dlp#general-options), not browser automation. Test query/page isolation, key omission, library hits and replay. Use [YouTube video-only search](https://github.com/yt-dlp/yt-dlp/blob/master/yt_dlp/extractor/youtube/_search.py) with the existing flat metadata reader and download preflight. Keep seat budget and queue publication atomic. Use [React cleanup](https://react.dev/reference/react/useEffect) for changing events and [table headers](https://www.w3.org/WAI/tutorials/tables/one-header/) for the existing subject view. Inspect audit and screenshots for credential exclusion and readable paging.

Full reports: `governance/research/sourcebook_toolbox_20261214/01_repo_reuse_map.md` (code, file and line) and `02_field_research.md` (57 sources read, listed there).

**Reuse (repo).**

- Paced client `voxvulgi_gates`: `Fetcher`, `FetchPort`, per-host gate in `sb_host` (page 2 s, 2,000 a day; picture 1 s, 5,000 a day; refusal wait 1 h doubling to 1 day), address guard, challenge scan, refused domains, no cookies, no automatic redirects.
- Capture `voxvulgi_adopt/src/fetched.rs` (`place`, `settle`) and the engine's `Acquisition::finalize_guarded`.
- Picture-link extraction in `engine/src/image_batch.rs`: `extract_image_candidates`, `extract_nested_image_urls`, `guess_fullsize_variants` (private today).
- Command registry, seats with verified actor, `vv` client, book sync, calendar placement.
- Packaged yt-dlp runner (`run_yt_dlp_metadata_batch_with`).

**Missing (repo).** Live fetching is locked to fixtures in three places (`host/src/fetch.rs:90`, `gates/src/fetcher.rs:96-100`, the fixture-origins flag); no robots handling; no single-page read; no single-picture capture (needs a running image job; `CaptureInput` has no subject; `event_id` never set); seats may call two reads; no site record; `sb_source` takes only four services or `x`; no search; no seat-callable run status; the host crate has 16 lines left of 4,450.

**Field patterns adopted.**

| Pattern | From | Here |
|---|---|---|
| Server-owned pacing; a wait is answered with a retry time, never queued silently | Firecrawl, Crawl4AI, Hydrus | the host gate answers BUSY with `retry_after` |
| Cache with `max_age` and a cache-only mode, so repeats never re-hit a site | Firecrawl, Crawl4AI | `page.read` and `search.*` |
| Job id, polling, cursor | Firecrawl, Apify | `pictures.get` and `run.status` |
| Normalised URL as the seen key next to the content hash; distinct "already have" answers | Hydrus | page key; `known` on picture rows; second find |
| Per-host request ceiling and daily budgets | Hydrus, Scrapy | the existing gate, plus per-seat day budgets |
| Tiered suspension by error kind | SearXNG | the gate's refusal waits; search providers suspend separately |
| robots.txt per RFC 9309 | RFC 9309, MCP fetch | not built: operator decision of 2026-12-14 ("Discard the robot rules, this is bloat") |
| Official search services first | field evidence of CAPTCHAs on scraped Google and DuckDuckGo in 2026 | Naver and Brave by key; no scraped result pages |
| Few tools with "which tool when" guidance | Firecrawl MCP | `vv sourcebook help` and the manual topic |

**Rejected.** Browser impersonation and cookie acquisition (evasion). The Image Max URL script as a dependency (7 MB of code, not data). Scraping Google Images (blocked). gallery-dl as the fetcher (global, not per-host pacing; no provenance model of ours; and no extractor for asiachan or kpopping). Queue-and-wait inside the bridge (holds a connection; the bridge allows 16).

**Asset catalog (create-assets discovery, 2026-12-14, origin `c56a1db`, 88 assets).** No asset owns robots rules, picture-link extraction, a site rule table, search clients, stills helpers, a dig ledger or actor budgets. `HOST-PACING-GATE-ASSET-001` covers pacing and per-class daily caps only (already used, pin `513b686` current, as is `address-guard`). `hsk-studio-web` and `Ferric_Forager` need rust 1.97.1; VoxVulgi builds with 1.91.1. The robots question is closed: the operator dropped robots handling on 2026-12-14. The parity checker was not run.

**Not verified.** Naver's classic developer terms (page refused the fetch; the Naver Cloud API hub page was read). Which scraped engine blocks a home connection fastest. Real pace limits of any site.

</topic>

<topic id="design" wp="WP-0373" summary="Commands, tables and rules">

# Design

**Crates.** New `voxvulgi_toolbox` (tables, rows, plans, descriptors, ledger rules; no engine, no network). The engine-facing glue cannot fit the host (16 lines left): lead decision at MT-01, default a second engine-facing crate `voxvulgi_toolbox_host`, with the "only the host names the engine" rule amended to name both. robots handling goes in `voxvulgi_gates` (the only crate that may name `ureq`).

**Commands** (all through `/agent/command`; "seat" = on the seat allow-list).

| Command | Effect | Seat | Input | Answer |
|---|---|---|---|---|
| `sourcebook.sources.list` | Read | yes | `{subject_id?, cursor?, limit?}` | sources with service, link, state, added by, read state, counts |
| `sourcebook.sites.list` | Read | yes | `{cursor?, limit?}` | sites with state, wait until, last visit, pages, pictures new and known |
| `sourcebook.source.add` | Write | yes | `{subject_id, link, kind: account\|site\|page\|video, note?}` | `{source_key, created, state}` |
| `sourcebook.page.read` | Write | yes | `{url, subject_id?, event_id?, max_age_s?, cache_only?}` | `{page_key, url, final_url, from_cache, fetched_at_ms, status, title, pictures[], links[], next_link, truncated}` or a refusal, `BUSY` and `TOO_MANY` with `retry_after_ms`; `event_id` is 64 lowercase hex (VV-0373-TD-010) |
| `sourcebook.pictures.get` | Write | yes | `{subject_id, event_id?, items: [{picture_link, page_link?}] (1 to 50)}` | `{run_id}` |
| `sourcebook.run.status` (existing name, extended) | Read | yes, own runs | `{run_id}` | per item: `new` with scrape id, `known`, `refused` with reason, `failed`, `waiting` |
| `sourcebook.search.pictures` | Write | yes | `{query, provider, page?, subject_id?, event_id?, max_age_s?}` | `{results[]: picture_link, page_link, width, height, title, known}` |
| `sourcebook.search.videos` | Write | yes | `{query, limit (1 to 20), subject_id?}` | `{results[]: url, title, duration_s, channel, held}` |
| `sourcebook.dig.open` | Read | yes | `{subject_id, event_id?}` | branches with no end state |
| `sourcebook.dig.report` | Read | yes | `{subject_id, event_id?}` | per branch: calls, pages, pictures new and known, last outcome, end state |
| `sourcebook.branch.close` | Write | yes | `{subject_id, event_id?, branch, state, note?}` | `{closed}` or refused with what is missing |
| `sourcebook.fetch.pause` | Write | no | `{paused}` | `{paused}`; operator switch: every toolbox fetch refuses while on; a seat is refused |
| `sourcebook.fetch.state` | Read | no | `{}` | `{paused, actor, verified, updated_at_ms}` for the Options switch; a seat is refused |

**Tables** (free text through `voxvulgi_kernel::text`, VV-0372).

- `sb_site`: one row per site key (the host gate's key): state, first and last visit, counters, who added it. Derived, not journaled. Pacing stays in `sb_host`.
- `sb_source`: gains services `site`, `page`, `video` and via `agent`, `operator`; `added_by`.
- `sb_page`: one row per normalised URL: fetched time, status, title, picture and link lists (capped), counts. The cache.
- `sb_visit`: one row per tool call: seat, subject, event, branch, kind, host, counts (seen, new, known), outcome.
- `sb_branch`: subject, event, branch key, end state, closed by, note; reopened by any later visit that yields a new picture.
- `sb_search`: provider, query, page, time, results (capped). The search cache.
- Seat day counters in `sb_meta` (survive a restart).

**Branch.** A branch key is a site (registrable domain), a source key (an account) or a search (`provider:query`). End states, from the operator's template: `yielded`, `duplicate_saturated`, `wrong_or_noisy`, `thumbnails_only`, `blocked`, `nothing_new`. VoxVulgi accepts `nothing_new` and `duplicate_saturated` only when its own `sb_visit` rows for that branch show at least one completed read and no new picture in the last three; `blocked` only when the gate holds a refusal for that host; otherwise the answer says what is missing. `dig.open` lists, per event, every source and site of the subject without an end state.

**Fetching rules** (all of packet 11's stay): one gate per host for every request of every tool; a waiting host answers BUSY with the time; stop on refusal, challenge page or cross-host redirect; no cookie; address guard; refused domains; no robots handling (operator decision of 2026-12-14, replacing OD9 of 2026-12-13); picture files fetched only from a page VoxVulgi read or a link the caller names with its page; page text and links are returned as data and never acted on by VoxVulgi.

**Budgets** (defaults; confirmed at MT-02): per seat per day 1,000 page reads, 2,000 pictures, 200 searches, 50 sources added; per host the gate's caps. Over a budget: `TOO_MANY` with the reset time.

</topic>

<topic id="red-team" wp="WP-0373" summary="Red team">

# Red team

| Risk or failure | Control (in acceptance or a microtask) |
|---|---|
| Agents fan out over many sites and the home connection is flagged | One request per host at a time; daily caps per host and per seat; first refusal parks the host for 1 h doubling; the operator's pause switch; the sites list shows every host touched today (A06, A07, A16) |
| An agent loops on the same page or query | Cache by normalised URL and by query; repeats answer from cache and count as no visit (A08, A12) |
| Agent-supplied URL points inside the home network | The address guard in the resolver, unchanged; public policy only on installed profiles; loopback only on isolated profiles (A06) |
| A page carries instructions for the agent | VoxVulgi returns page content as data in named fields; the manual tells agents so; VoxVulgi never follows a link by itself (A09) |
| "Nothing new" claimed without digging | `branch.close` checks VoxVulgi's own counts (A14) |
| Wrong person's pictures enter a book (38 wrong downloads in job 0006) | Agent pictures carry "added by <seat>" and are filterable; Facial stays the sorter; one command removes a seat's day from the books without deleting files (A11) |
| Search key leaks into evidence or logs | Keys live in app config, never in a row, a trace, a receipt or an answer (A12) |
| Live switch-on breaks packet 11's fixture proofs | Fixture profiles keep their path; installed startup gets its own install; both proven (A06, A17) |
| The operator's subscription rows change | Byte-identical proof, as every Sourcebook packet (A17) |
| Capture crash mid-run | The packet 11 repair table covers it; rerun of a run id adds nothing (A10) |
| Host crate over its limit | New crate; size tests updated by rule, not by raising the host limit (A01) |
| Search service ends (Google ends 2027-01-01, Bing ended 2025) | Providers behind one trait; a provider without a key is simply absent from capabilities (A12) |

</topic>

<topic id="microtasks" wp="WP-0373" summary="Order of work">

# Microtask plan

Each microtask ends in something an agent or the operator can use.

1. **MT-01 Know.** Crate, tables, `sources.list`, `sites.list`, `source.add`, seat allow-list with writes and day counters, `vv` subcommands, the type-in box on the subject page.
2. **MT-02 Live fetch.** `sb_site` states, public address policy on installed profiles, budgets (the Options pause switch is built in MT-03). Carried in from the MT-03 reviews (`wp_runs/WP-0373/mt03/review_1_code.md`, `review_2_recheck.md`), to settle before a real site is read: a `waiting` or `refused` site state that is never cleared (F8); `operation_id` not used for replay (F12); `sb_page` growing without a bound, reads running in Safe Mode, no trace row per read, capabilities reading the store on each call (F13); pages decoded as UTF-8 only, which older Korean sites break; page reads sharing a site's day cap with the operator's crawl and two callers reading one uncached page at once (F5 rest); a captcha page that also holds a link kept as a page (F3 rest); a read with redirects lasting longer than `vv`'s 10 s wait (N3); the Options pause button pressed through `ui_action` with the full key recorded as `operator` (N5). From the MT-03 hidden-app proof (`mt03_proof/result.md`): a captcha-only page marks the site refused but the host gate does not wait, the next request left 2.3 s later. From the asset's last review (`wp_runs/WP-0373/mt02/review_3_asset_pace_round4.md`, P3), for the pin move: scan for a challenge before reporting success; drain `take_changes()` after every `acquire`, `try_acquire` and `succeeded`, also on the refused path; use `refused` and `succeeded`, not the old method names; one host key spelling for `set_pace`, `pace` and the fetch; the store reads the new optional fields as optional and its test calls `check_host_store`; always pass `set_by`; do not build "the site asked to wait until" from `site_asked` and `wait_until_ms` together; log `unknown_wait_class`. No robots. Built after MT-03.
3. **MT-03 Read a page.** `page.read` with the engine's extractors made callable, cache, visit rows; the pause switch (`fetch.pause`, `fetch.state`, the Options control) moved here from MT-02; the toolbox split into `voxvulgi_budget`, `voxvulgi_pages` and `voxvulgi_toolbox`. Fixtures only. DONE 2026-12-16 (`wp_runs/WP-0373/summary.md`).
4. **MT-04 Get pictures.** Link-pair capture run with subject and event, `run.status` for seats, book and placement, "added by".
5. **MT-05 Dig ledger.** `sb_branch`, `dig.open`, `dig.report`, `branch.close`.
6. **MT-06 Search.** Provider trait, Naver and Brave by key, Options key entry, `search.videos` through yt-dlp, caches.
7. **MT-07 Screen and manual.** Sources and digging on the subject page; manual topics for the operator and for agents; `vv sourcebook help`.
8. **MT-08 Proof.** Fixture sites, scripted agent session through `vv`, hidden-app proofs, core build, live canary on the operator's go, summary.

</topic>
