---
file_id: sourcing-manager-planning-20261203-round-1-acquisition
file_kind: research_report
updated_at: 2026-12-03
role: acquisition_and_sources
round: 1
---

<topic id="recommendations" summary="Ten recommendations with what, why, reuse, risk, proof">

# Acquisition and sources: recommendations

Names are working labels. "Start value" means a proposal to tune by measurement, not a verified limit.

| # | What | Why | Reuses | Risk → mitigation | Proof |
|---|---|---|---|---|---|
| A1 | Four fixed source fields (family, platform, route, capture kind), filled by VV from the URL and account roster, never typed | 579 free strings in 705 rows; no roll-up possible | `ingest_provenance`, `media_source_identity` | Unknown host → stored as `other_web` + host, listed in a report | Map the 705 old rows; report unmapped count |
| A2 | One fetch layer in four tiers: yt-dlp, gallery-dl (enumerate only), VV crawler + site profile, few code adapters | 53 gallery and 21 search scripts were one loop with different constants | yt-dlp runner, child-process control, `ImageAcquisition`, `image_batch.rs` | Extractor breaks on site change → pinned version, health check, gated update | One command each for a kpopping slug list, a Naver query list, an X account |
| A3 | Site profile records: shipped knowledge + learned values | Knowledge died with each throwaway script | `DEFINE TABLE IF NOT EXISTS` pattern | Profile rot → `verified_at`, health check, stale flag | Profile edit changes behaviour without a build |
| A4 | One host gate for all network work: budgets, Retry-After, backoff with jitter, circuit breaker, plain hold reasons | Old job: 1–17 workers at 0.02–3 s, blocked on five hosts; VV has no per-host limiter | YouTube cooldown and canary, `RetryKind` ladders | Limits learned too fast → never below shipped floor | Local test server returning 429, 403, challenge page, truncated body; no real site hit |
| A5 | Frame lane on videos already in the library; analyse keyframes in memory; write only chosen frames; a frame is (video, timestamp) first | `fps=4` wrote 14,400 files per video hour; about 58,000 frames sat unused | `ffmpeg.rs`, archivers, MKV policy | Misses good frames → density levels, re-extract by timestamp | Benchmark three videos, old versus new |
| A6 | Hash once at arrival from bytes in memory (sha256, perceptual hash, blur, size, thumbnail); backfill by one slow worker | 8,626 of 8,626 rows `phash: not_computed`; VV once re-hashed per poll | `sha256_of_file`, `media_file_digest_cache` | NAS stalls → one file at a time, byte cap | Disk counters during a 10,000-image backfill |
| A7 | Near-duplicates by in-memory scan per subject; group for review, never delete | Old scripts auto-rejected valid shots | Facial owns the decision (R2) | False groups → thresholds are data | Known variant pairs from job 0007 |
| A8 | Calendar pre-filled from ranked public sources as "unconfirmed" | Timeline was the best artifact and came in week three | Obsidian event store, job 0007 registry | Same-name person → evidence link per entry | Share of entries the operator corrected |
| A9 | Archive lookup as a standard dead-link step | No archive tool in any old job | Host gate, profile | Archive answers 429 → tiny budget | 50 dead URLs from old ledgers |
| A10 | Canonical media identity per platform before download | URL spelling variants defeated dedupe | `media_source_alias` | Wrong merge → rule is profile data, testable | Variant URLs resolve to one identity |

</topic>

<topic id="source-taxonomy" summary="Fixed families, platforms, routes, capture kinds">

## Source taxonomy (A1)

Old strings such as `youtube_fancam_multi_uploader` mixed four things. Split them.

| Family (who published) | Examples |
|---|---|
| `official` | Agency site, official SNS, Weverse, label channel |
| `partner` | Brand campaign, magazine pictorial, broadcaster channel |
| `press` | Newsen, Xportsnews, OSEN, Dispatch, photo agencies |
| `fansite` | Dedicated single-subject fan photographers |
| `fan_account` | Reposters, update and multi-member accounts |
| `community` | DCInside, theqoo, instiz, Pann, Reddit, Naver Cafe |
| `aggregator` | kpopping, asiachan, Fandom, Pinterest, wallpaper sites |
| `operator` | Manual drop |
| `unknown` | Must be resolved before a branch closes |

| Platform group | Fixed values (new value = new site profile) |
|---|---|
| Social | `x`, `instagram`, `tiktok`, `youtube`, `weibo`, `bilibili`, `threads`, `bluesky`, `facebook`, `tumblr`, `pinterest`, `lofter`, `xiaohongshu`, `weverse` |
| Korean portals, communities | `naver_blog`, `naver_cafe`, `naver_news`, `daum_cafe`, `tistory`, `dcinside`, `theqoo`, `instiz`, `nate_pann`, `fmkorea` |
| Other | `reddit`, `kpopping`, `asiachan`, `fandom`, `wikimedia` |
| By host | `press_site`, `official_site`, `brand_site`, `shop_cdn`, `other_web` |
| Search (route only) | `naver_search`, `bing`, `yandex`, `daum_search`, `google` |
| Archive (route only) | `wayback`, `other_archive` |

- **Route**: `account_enumeration`, `gallery_listing`, `page_extract`, `search`, `feed_or_api`, `archive_recovery`, `operator_upload`. Search engines and archives are routes, not families: a press photo found through Naver search is `press`.
- **Capture kind**: `original_still`, `video_frame`, `video_cover`, `derivative`. The old job counted covers and crops as primary stills; now it is a filter.
- Family comes from the account's roster type or the profile default. The families fit performers and fashion houses unchanged. Migration keeps the old string as `legacy_label`.

</topic>

<topic id="fetch-layer" summary="What to reuse, what needs an adapter">

## Fetch layer (A2)

| Tier | Tool | Covers | Verified |
|---|---|---|---|
| 1 | yt-dlp (in VV) | Video, channel and search listing, metadata | Pacing flags `--sleep-requests`, `--sleep-interval`, `--max-sleep-interval`, `--limit-rate`; `--dump-json`, `--flat-playlist`, `--download-archive`, `--download-sections`. Unlicense |
| 2 | gallery-dl, bounded child | X, Instagram, TikTok, Weibo, Pinterest, Tumblr, Reddit, Naver Blog, Fandom, Wikimedia, Lofter, Bluesky; about 350 sites | v1.32.21 (2026-11-21), near-weekly releases, development moved to Codeberg, GPL-2.0, Python 3.8+, Windows exe. X, Instagram, TikTok, Pinterest need cookies |
| 3 | VV crawler + site profile | Press and fan galleries, image search engines, generic pages | VV crawler is pure Rust, already picks srcset-best and strips thumbnail parameters |
| 4 | Small code adapters | DCInside, MediaWiki API, Wayback CDX, numbered-file probing | Absent from gallery-dl's list: DCInside, kpopping, Tistory, Daum, Threads, Duitang, Xiaohongshu |

- **gallery-dl enumerates, VV downloads.** `-j` / `--resolve-json` with `--no-download` returns media URLs and post metadata. VV downloads through the host gate and `ImageAcquisition`: one identity check, one provenance record, one limiter, no tool-chosen file names (R7). Exception: media URLs that only work inside the tool's session; then gallery-dl downloads to staging and VV imports.
- Exit codes become hold reasons: 4 extraction/HTTP, 8 challenge, 16 sign-in, 32 bad input (from `exception.py`; combination rule UNVERIFIED). `extractor.twitter.ratelimit=abort` makes the child stop so VV owns the wait.
- **One adapter replaces the scripts.** The 26 kpopping scripts differed in a slug list; 19 press scripts in an id list and one regex; Naver scripts in queries and caps. Each becomes stored profile + supplied list.
- Open points for other roles: the sign-in window has three fixed providers (X, Weibo, Pinterest, Naver missing); gallery-dl joins the offline payload (GPL applies to that separate binary; legal reading UNVERIFIED); Instagram stays on Instaloader and shares one account budget.

</topic>

<topic id="site-profile" summary="Site knowledge as a record, with example">

## Site profile (A3)

Two rows per site: shipped (reviewed) and learned (written by VV). Example built from census facts:

```yaml
profile_id: kpopping
platform: kpopping
default_family: aggregator
hosts: [kpopping.com, legacy.kpopping.com, cdn.kpopping.com]
adapter: page_profile
enumerate:
  sitemap: "https://kpopping.com/sitemap.xml?type=kpics&page={n}"
  match: token_boundary        # "chaerin" must not match "haerin"
list_gallery:
  input: slug
  extract: {json_key: "albumImages[].src", skip_contains: [thumb, icon]}
original_rules:
  - {replace: "kpopping.com/documents/", with: "legacy.kpopping.com/"}
identity_key: path_without_host
pacing: {max_connections: 1, min_interval_ms: 2000, jitter_pct: 30, daily_requests: 1500}
block_signals: {status: [403, 429], body_markers: [captcha], truncated_body: true}
sign_in: {required: false}
health_check: {url: "https://kpopping.com/", expect_status: 200}
query_shapes: ["sitemap page range", "slug + year"]
dead_ends:
  - {finding: "galleries reuse images; 1,459 of 1,500 exact duplicates", source: job_0006}
verified_at: 2026-05-08
learned:
  safe_interval_ms: 2000
  last_block: null
  yield: {requests: 0, new_items: 0, duplicates: 0}
```

kpopping answered HTTP 403 to one automated fetch during this research; a health check catches that before a run. Dead ends are dated so they can be retried. Yield counters give "saturated" from numbers, not from an agent's sentence (R5).

</topic>

<topic id="staying-unblocked" summary="Host gate, budgets, backoff, breaker, learning">

## Staying unblocked on one home connection (A4, R16)

1. Permit key = host, plus account when signed in. One gate for agents, jobs and child tools.
2. Work queued per host, served round-robin: no host is bursted, none starves.
3. Start caps: 6 connections in total, 1 per page host, 2 per image CDN. One reused connection per host.
4. `Retry-After` honoured (seconds or date; 429 and 503). Otherwise backoff with full jitter, 30 s doubling to 6 h, like VV's YouTube cooldown.
5. Breaker: 3 block signals in 10 requests, or one challenge page, pauses the host. One canary request after the cooldown decides. This is VV's YouTube policy row generalised to (host, account).
6. Block signals include challenge text in a 200 page, login redirect, body shorter than declared, JPEG without end marker (the DCInside case), sudden empty listings.
7. Challenge or CAPTCHA = stop and tell the operator. Never solved, never routed around.
8. Hold reasons in plain words: "theqoo paused until 14:20: 'too many requests' three times. Nothing to do." / "X paused: sign-in expired."
9. Sign-in health check before a run, reusing the WP-0355 tests.
10. Child tools get pacing flags from the profile.
11. Counters reach the database in batches (30 s or 100 requests).

| Host class | Start interval | Start daily cap | Basis |
|---|---|---|---|
| Unknown site | 2 s ± 30% | 2,000 pages | Proposal |
| Korean community | 4 s | 500 pages | Old job blocked |
| Image search engine | 3 s | 300 queries | DuckDuckGo IP block |
| YouTube video | 10–20 s | 20/hour, 150/day | yt-dlp wiki: guest about 300 videos/hour, 5–10 s delay advised; old job walled after 133 |
| Signed-in X, Instagram | 3 s | per-account cap | Proposal |
| Wayback | 5 s | 1,000 | 429 protections since 2026-09-15 |
| MusicBrainz | 1 s | none | Published limit |

**Learning**: after 200 clean requests the interval shrinks 10%, never below the shipped value. After a block it doubles, and 1.5 × the blocked interval becomes the new floor in the learned row.

Crate `governor` 0.10.4 (MIT, 2025-12-16, GCRA) has a synchronous `check()` and a keyed limiter, so it fits an engine without an async runtime. It paces in-process requests; budgets and cooldowns are VV rows because they must survive restarts.

</topic>

<topic id="video-frames" summary="CPU-only sparse frame method and cost">

## Video frame lane (A5, R6, R19)

A fancam is one continuous shot, so scene-cut detection finds nothing in it. The useful test is how different a frame looks from the last kept one.

1. Input is a video already in the VV library (YouTube, TikTok, Instagram). The video is kept, so nothing is downloaded twice.
2. Analysis: ffmpeg decodes keyframes only (`-skip_frame nokey`), scales to 360 px, pipes frames to VV. Nothing touches disk. Hardware decoding is off by default in ffmpeg (verified); VV adds a thread cap and low priority.
3. Per frame in memory: perceptual hash and blur score. Keep a frame at least N bits from recent kept frames and 1 s later; in each similar group keep the sharpest. Blur threshold is relative to the video.
4. Cap per video: start value 150, or 300 for short single-person videos.
5. Extract full-resolution frames only for chosen timestamps. They are keyframes, so each costs one decoded frame.
6. Record video item id, timestamp, hashes, blur. The file can be re-made any time.
7. Levels: `sparse` (keyframes), `normal` (1 per second, videos under 10 minutes), `dense` (operator opt-in).
8. No identity work here; that is Facial's (R2).

| Per hour of 1080p video (estimates, UNVERIFIED) | Old `fps=4` | New sparse |
|---|---|---|
| Frames decoded | 108,000–216,000 | 720–1,800 |
| Files written | 14,400 | 150–400 |
| Disk | about 3.4 GB (0.24 MB per file, job 0007 average) | 35–95 MB |
| CPU | 10–40 core-minutes | under 1 core-minute |

The old 1,200,000-frame target is about 83 video hours and 290 GB. ffmpeg `select='gt(scene,X)'` (docs: 0.3–0.5 is sane) and `mpdecimate` stay as options for edited shows. PySceneDetect (v0.7.3, 2026-11-08, BSD-3-Clause, Python + OpenCV) is rejected as a dependency: ffmpeg already detects cuts.

</topic>

<topic id="dedupe" summary="Exact and near-duplicate handling on CPU">

## Duplicates (A6, A7, A10)

- **Before download**: canonical identity from the profile (X media id, Pinterest path, decoded Naver `src`). Saves requests and disk.
- **Exact**: sha256 of bytes in memory, as VV does today.
- **Near**: 64-bit hash from `image_hasher` 3.1.1 (MIT or Apache-2.0, 2026-02-21; maintained fork of `img_hash`, whose last release was 2021). Store the algorithm name with the hash.
- **One decode, four products**: size, thumbnail, hash, blur score.
- **Lookup**: scan all hashes of the same subject in memory. 2.4 million values are 19 MB; a scan takes milliseconds (arithmetic estimate). No index needed.
- **Policy**: distance 6 groups stills, 8 groups frames (old job values). Groups are a review aid. A smaller copy is marked superseded, not deleted.
- **Backfill** (R21): one worker, one file at a time, byte cap, checkpoints, cached by path, size and modified time, outside any database write lock.

</topic>

<topic id="calendar-seeding" summary="Where the timeline can be pre-filled from">

## Calendar seeding (A8, R4, R8)

| Source | Gives | Reliability | Automation |
|---|---|---|---|
| Obsidian event store (Facial reads it), job 0007 registry | Curated past events | High; format NOT_INSPECTED | One-time import |
| Official: agency notices, Weverse artist calendar | Future appearances | High | Weverse calendar app-only in June 2025; web UNVERIFIED |
| VV subscriptions on official accounts | Exact post and upload dates | High | Already in VV |
| Music-show line-ups | Date, group presence | High for date | UNVERIFIED |
| Press photo desks | "Something happened that day" | High, past only | Site profile |
| Wikidata, Wikipedia, MusicBrainz | Releases, tours, awards | Medium-high; thin for fansigns, airports | Open APIs |
| Fan wikis (Fandom, Namu Wiki) | Deep past lists | Medium | Fandom API; Namu terms UNVERIFIED |
| Community calendars: kpopofficial.com, Soompi masterlists, blip app | Announced events | Medium | Web pages; blip app-only |
| Date clusters from fansite posts | Unlisted events (175 → 456 in old job) | High recall, unlabeled, some wrong-group rows | Automatic |

Each seed keeps source, evidence link, date precision, time zone and confirmed / probable / unverified. Two independent sources give probable; only the operator confirms. Schedule sources are profiles of kind `schedule`, so other subject types plug in the same way.

</topic>

<topic id="archive-lookups" summary="Wayback CDX for dead links">

## Archive lookups (A9)

Trigger: 404, 410, access-denied, dead host, or a vanished roster fansite.

- `web.archive.org/cdx/search/cdx` with `output=json`, `fl=timestamp,original,mimetype,statuscode,digest,length`, `filter=statuscode:200`, `filter=mimetype:image/.*`, `collapse=digest`; `matchType=prefix` or `domain` lists everything a dead site had; `showResumeKey` pages results (verified in the CDX README).
- Take the largest capture per URL. Raw bytes via the `id_` playback form (secondary sources only: UNVERIFIED).
- Keep the original URL as identity; add `recovered_via` and capture time.
- No published numeric limit; 429 blocking since 2026-09-15 (Archive blog).
- Not used: archive.today (challenge pages); saving pages into the archive.

</topic>

<topic id="gaps-qol-failures" summary="Gaps, quality-of-life wins, failure scenarios">

## Gaps, wins, failures

**Gaps in the operator's ideas**: "dig every site" has no stop rule (yield counters give one). Public calendars miss fansigns and airports (date clusters fill in, unlabeled). Frames need the video kept or re-downloaded. Neutral file names (R7) make VV's records the only link, so record and file must be written together.

**Quality-of-life wins**: a "why is nothing happening" list of held hosts with resume times; "hosts without a profile" and "duplicate-only sources" reports; "more frames around this one" (±5 s); "look in the archive" on a dead link; calendar entries showing which families are still empty.

| Failure | Mitigation |
|---|---|
| Site changes, extractor yields nothing | Health check, zero-yield alarm, pinned version |
| Sign-in expires mid-run | Sign-in hold for that account; other hosts continue |
| Operator browses the same site | Conservative defaults; breaker reacts |
| Partial file accepted | Length and end-marker check before recording sha256 |
| Counter writes flood the database | Batched, single writer |
| Backfill hammers a NAS | One worker, byte cap |
| Frame cap hides the good moment | Density levels, re-extract by timestamp |
| Calendar seed is the wrong person | Evidence link, unconfirmed until ticked |
| Platform limits the operator's account | Per-account budget, hold on first warning |

</topic>

<topic id="resolved-and-operator-questions" summary="Technical answers and operator questions">

## Resolved inside the team

gallery-dl enumerates and VV downloads. Frames use hash distance; cut detection is optional. Near-duplicate lookup is a plain scan. `governor` works without async. VV, not the child tool, waits on a rate limit. Hashing happens at arrival.

## For the operator

1. May VV use your own signed-in X account (later Weibo, Pinterest, Naver) like it uses YouTube, Instagram and TikTok today? The platform could limit that account. Default: yes for X, slowly.
2. When a site pauses VV, may it wait hours or a day and work elsewhere? Default: yes.
3. Keep videos after frames are taken (more disk, no re-download) or delete them? Default: keep, with a size limit you set.
4. Most frames from one video? Default: 150; 300 for short single-person videos.
5. Pre-fill the calendar from public schedules as "unconfirmed" entries you tick? Default: yes.
6. Limit how much of the home connection VV uses? Default: 6 connections at once, no data limit.

</topic>

<topic id="sources" summary="Read, not verified, rejected">

## Sources read (2026-12-03)

- https://github.com/mikf/gallery-dl ; https://codeberg.org/mikf/gallery-dl/releases ; in that repo: `docs/configuration.rst`, `docs/options.md`, `docs/supportedsites.md`, `gallery_dl/exception.py`
- https://github.com/yt-dlp/yt-dlp (README) ; https://github.com/yt-dlp/yt-dlp/wiki/Extractors
- https://ffmpeg.org/ffmpeg.html ; https://ffmpeg.org/ffmpeg-codecs.html ; `select`, `mpdecimate`, `blurdetect` pages at https://ayosec.github.io/ffmpeg-filters-docs/8.0/ (per-filter mirror)
- https://github.com/Breakthrough/PySceneDetect
- https://crates.io/api/v1/crates/governor ; https://docs.rs/governor/latest/governor/struct.RateLimiter.html ; https://crates.io/api/v1/crates/image_hasher ; https://github.com/qarmin/img_hash ; https://crates.io/api/v1/crates/img_hash
- https://github.com/internetarchive/wayback/tree/master/wayback-cdx-server ; https://blog.archive.org/2026/09/15/an-update-on-wayback-machine-access/
- https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Retry-After ; https://musicbrainz.org/doc/MusicBrainz_API/Rate_Limiting
- Search results only (pages not opened): https://weverse.io/notice/27504 ; https://kpopofficial.com/category/kpop-comeback-schedule/ ; Soompi tour masterlist ; blip App Store listing. https://kpopping.com/calendar returned 403.

**Not verified**: gallery-dl exit-code combination; GPL bundling reading; `id_` playback form; Wayback numeric limits; all cost estimates and start budgets; Weverse web calendar; Namu Wiki and broadcaster automation; VV `tools.rs` provisioning and `media_file_digest_cache` fields.

**Rejected**: `img_hash` (stale since 2021); PySceneDetect as a dependency; third-party mirrors and reader proxies (TwStalker, nitter, picnob, `r.jina.ai`: blocked, previews only); archive.today; a BK-tree index (not needed at this size); browser automation as default; `fps=4`.

</topic>
