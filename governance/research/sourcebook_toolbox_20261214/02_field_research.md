---
file_id: sourcebook-toolbox-field-research
file_kind: research_report
updated_at: 2026-12-14
wp: WP-0373
author: research subagent, saved by the lead unchanged
---

<topic id="field-research" wp="WP-0373" summary="How proven tools solve the same problems; URLs read">

# Agent toolbox field research (read 2026-12-14)

Refs `[n]` point to the URL list at the end. Nothing was written to disk. One addition beyond web research: I read the ffmpeg 8.1.1 docs bundled with the local install and ran a short pipe-only ffmpeg timing test, because two ffmpeg.org pages would not load fully.

## 1. gallery-dl
- **Organisation:** one module per site in `gallery_dl/extractor/`, listed in `__init__.py` [8]. Each class carries a URL regex `pattern`, `directory_fmt`, `filename_fmt`, `archive_fmt` and an optional `request_interval`.
- **Pacing keys [1]:**
  - `sleep`: default 0, before each download.
  - `sleep-request`: default 0; many sites `"0.5-1.5"`; weibo, flickr and pexels `"1.0-2.0"`; some `"2.0-4.0"`.
  - `sleep-429`: 60 s.
  - `retries`: 4; `timeout`: 30.
  - `downloader.*.rate`: null (bytes per second).
- **429/403 [5]:** 5xx and 429 are retried up to `retries`, with a wait of at least `sleep-429`. 403 is not retried unless listed in `retry-codes`. Cloudflare/DDoS-Guard challenges are detected and raised as `ChallengeError`. I saw no `Retry-After` handling in `common.py`. The request timestamp is class-level, so pacing is global, not per host.
- **Archive [7]:** SQLite table `archive(entry TEXT PRIMARY KEY)`; key is `archive-prefix` (default `{category}`) plus `archive_fmt`, e.g. weibo `{status[id]}_{num}`. It is keyed on site ID, not content hash. `archive-mode: memory` commits only after the job succeeds.
- **Provenance [1]:** per-file metadata dict; `url-metadata`, `http-metadata` and `version-metadata` keys; `metadata` postprocessor (json/jsonl); `hash` postprocessor (md5, sha1).
- **Site support [2][8]:** Pinterest, Naver Blog, Weibo and Zerochan exist. There is **no asiachan and no kpopping extractor** (both `.py` paths return 404).
- **Reaching full size:**
  - Pinterest: `pin["images"]["orig"]`, or swap the size segment for `/originals/` [3].
  - Naver Blog: take `data-lazy-src`, change `://post` to `://blog`, drop the `?type=` query, retry decoding as EUC-KR [6].
  - Weibo: `pic["largest"]`; guest cookies via the `genvisitor2` flow [4].
- **Take:** copy the per-site class shape, the default delay ranges and the 429 handling; make pacing per host and add `Retry-After`.

## 2. yt-dlp
- **Search:** `ytsearchN:query`; empty N means 1, `all` means `_MAX_RESULTS`, which is infinite for YouTube [11][12].
- **Flat entries [15]:** `--flat-playlist -j` gives `id, url, title, duration, channel, view_count, live_status`. `timestamp` is only approximate and needs the `approximate_date` extractor arg; an exact `upload_date` needs full extraction.
- **Archive [9][13]:** `--download-archive` stores extractor key plus video ID; `--break-on-existing` stops at the first known item.
- **Pacing:** preset `-t sleep` = `--sleep-subtitles 5 --sleep-requests 0.75 --sleep-interval 10 --max-sleep-interval 20` [14]. The wiki gives about 300 videos/hour for guest sessions (about 1,000 page/player requests), about 2,000 with an account, and recommends 5–10 s between downloads [10].
- **Take:** `search.videos` = flat search, filtered on duration/title/channel; budget full extractions well under 300/hour.

## 3. Image search
**SearXNG scrapers**

| Engine | Request | Parsed fields | Default state [22] |
|---|---|---|---|
| Bing Images [16] | `bing.com/images/async?q=&mmasync=1&first=&count=35` | `a.iusc@m` JSON: `murl` (original), `turl`, `purl` | enabled |
| DuckDuckGo [19][21] | `duckduckgo.com/i.js?o=json&q=&vqd=`; fetch the `vqd` token first; 100 per page | `image, thumbnail, url, width, height` | enabled |
| Naver [17] | `search.naver.com/search.naver?where=image&query=&start=`; step 50 | `var imageSearchTabData`: `originalUrl, thumb, link, orgWidth` | disabled |
| Yandex [18] | `yandex.com/images/search?text=&p=` | `data-state` JSON; largest of `dups+preview` | disabled |
| Google Images [20] | `tbm=isch` | `/imgres?` links: `imgurl, imgrefurl, w, h` | disabled |

- **Blocking evidence:** Google returned CAPTCHAs again in April 2026 [23]; in January 2026 users reported it "completely down" and DuckDuckGo showing CAPTCHAs [24]. The DuckDuckGo source says CAPTCHAs start when IP reputation drops [21]. Yandex signals a CAPTCHA with header `x-yandex-captcha` [18].
- **Not verified:** I found no primary evidence ranking the engines by how fast a residential IP is blocked. The practical reading is Bing most stable, DuckDuckGo fragile, Google unusable.
- **SearXNG suspension times [22]:** CAPTCHA 3600 s; 429 180 s; access denied 180 s; Cloudflare CAPTCHA 1,296,000 s.

**Official APIs**
- **Naver image search [25]:** `GET /search/v1/image`; `display` 1–100, `start` 1–1000, `sort` sim/date, `filter` all/large/medium/small; returns `link, thumbnail, sizewidth, sizeheight`; 25,000 calls/day. I read the Naver Cloud "API HUB" page; developers.naver.com could not be fetched, so the classic `openapi.naver.com` terms are unverified.
- **Brave [26][27]:** `GET api.search.brave.com/res/v1/images/search`; `count` up to 200, no paging; `properties.url` is the original image; $5 per 1,000 requests, $5 monthly credit, 50 requests/s.
- **Google Custom Search JSON API [28]:** closed to new customers; discontinued 2027-01-01.
- **Bing Search APIs [29]:** retired 2025-08-11.
- **Take:** Naver API first (best fit for K-pop), Brave second, scraped Bing behind a circuit breaker; skip Google.

## 4. Best image from a page
- **Candidates:**
  - `srcset`: browsers pick by density [34]; for us, take the largest `w` or `x`.
  - Lazy attributes: Mozilla Readability's `_fixLazyImages` copies `data-src`/`data-srcset` into `src`, drops base64 placeholders under about 133 characters, and unwraps `<noscript>` images [37].
  - Crawl4AI [35][36]: reads `src, data-src, srcset, data-srcset` and `<picture><source>`; adds a point for width or height over 150 px and for having a srcset; drops images scoring at or below `IMAGE_SCORE_THRESHOLD = 2`.
  - `og:image` and JSON-LD `ImageObject`: `extruct` returns both under `opengraph` and `json-ld`, with a `uniform=True` option [33].
- **Image Max URL (qsniyg/maxurl) [30][31][32]:** Apache-2.0; claims over 11,000 sites; last push 2026-12-13. Rules are imperative code in `src/userscript.ts` (161,447 lines, 7.4 MB) with example URLs as comments, so they are not usable as data. `userscript.user.js` works as a Node module. `sites.txt` mentions asiachan, kpopping, pinimg and sinaimg.
- **Take:** build our own small data rule table (host, regex, replacement, test URLs), using maxurl as a reference when porting a host; verify every rewritten URL and fall back to the original.

## 5. Stills from video (CPU)
- **ffmpeg 8.1.1 [38]:**
  - `select='gt(scene,0.4)'`: scene is 0–1; "between 0.3 and 0.5 is generally a sane choice".
  - `thumbnail`: `n` default 100, one representative frame per batch; memory grows with `n`.
  - `scdet`: threshold default 10 (scale 0–100).
  - `blurdetect`: built in, Marziliano metric.
  - `mpdecimate`: hi 768, lo 320, frac 0.33.
  - `-skip_frame nokey`: decodes keyframes only.
  - `-ss` before `-i` seeks to the previous seek point, then decodes and discards up to the position.
- **PySceneDetect [39][40]:** ContentDetector 27.0; AdaptiveDetector 3.0 (window 2, min content 15); HashDetector 0.35; HistogramDetector 0.2; `min_scene_len` 15 frames; `save-images` takes 3 per scene; `--frame-skip` and `--downscale` exist.
- **Sharpness:** variance of the 3×3 Laplacian; the source's threshold of 100 fit its own dataset and is "quite domain dependent" [44]. Rank within a scene instead of using an absolute cut.
- **Perceptual hash:** 64-bit dHash; distance 0 same, 1–10 variation, over 10 different [45]. imagededup's default `max_distance_threshold` is 10 of 64 [43].
- **CPU cost (my local test, synthetic 1080p30 H.264, single thread):** about 7 CPU-minutes per video hour at 5 Mbps, about 40 at very high bitrate. Scene select, `thumbnail` and `fps=` add 0–3% over decode; `blurdetect` at 2 fps about 10%. Keyframe-only costs about 0.5 CPU-minutes per hour (15–45 times cheaper). 60 fps roughly doubles decode. PySceneDetect cost was not measured.
- **Rust crates [41][42]:**
  - `image_hasher`: 4.0.0 released 2026-12-12, 3.1.1 in February 2026; active; aHash/dHash/pHash/blockhash. The major version is two days old, so review before pinning.
  - `img_hash`: dead since 2021.
  - `imageproc`: 0.27.0, June 2026; `laplacian_filter(&GrayImage) -> Image<Luma<i16>>`; compute the variance ourselves.
- **Take:** keyframe-only pass first, full decode with scene select only on request; keep the sharpest few per scene; collapse by dHash.

## 6. Agent-facing scraping APIs
- **Firecrawl [46]:**
  - Tools: `scrape`, `map`, `search`, `crawl`, `check_crawl_status`, `agent`/`agent_status`, with explicit "which tool when" guidance.
  - Crawl: returns `{id, url}`; poll `status` (scraping/completed/failed/cancelled) with `total, completed, next`; pages capped at 10 MB; results kept 24 h; `delay` forces concurrency 1.
  - Cache: `maxAge` default 2 days, max 7; 0 forces fresh; `minAge` is cache-only and returns 404 when empty; `storeInCache: false`.
- **Crawl4AI [47]:** `CacheMode` ENABLED/DISABLED/READ_ONLY/WRITE_ONLY/BYPASS; `RateLimiter(base_delay=(1.0,3.0), max_delay=60, max_retries=3, rate_limit_codes=[429,503])` per domain, exponential with jitter.
- **Apify [49]:** run returns `id, status, defaultDatasetId`; statuses READY through ABORTED; `waitForFinish` up to 60 s; results read from the dataset.
- **MCP fetch [48]:** one tool, `max_length` 5000 with `start_index` paging, 5 MiB cap, obeys robots.txt for model-initiated calls, honest UA `ModelContextProtocol/1.0 (Autonomous; +url)`; no cache and no rate limit.
- **Stagehand [50]:** `act`/`extract`/`observe`; browser-driving, not relevant here.
- **Take:** few tools with selection guidance; job ID plus polling with cursor paging; server-owned pacing; cache with `max_age` and a cache-only mode.

## 7. Politeness without evasion
- **robots.txt (RFC 9309) [52]:** 4xx means allowed; 5xx means assume full disallow; cache up to 24 h; parse at least 500 KiB. `Crawl-delay` is not in the standard, but CCBot honours it [54].
- **Scrapy [51]:** AutoThrottle start 5 s, max 60 s, target concurrency 1.0; next delay is the average of the previous delay and latency/N; non-200 responses never lower it. `DOWNLOAD_DELAY` 1 with ±50% jitter; `CONCURRENT_REQUESTS_PER_DOMAIN` 1; UA `Scrapy/VERSION (+https://scrapy.org)`.
- **Heritrix [53]:** delay = `delayFactor` × last fetch time, clamped (examples 5.0, 3000 ms, 30000 ms); retries wait 900 s; operator contact URL in the UA.
- **CCBot [54]:** "few seconds" per host, slows on 429/5xx, conditional GET, published IP ranges.
- **Not verified:** the `Retry-After` text in RFC 9110 (the page truncated before that section).
- **Take:** one in-flight request per host, 1–3 s base with jitter, latency-adaptive, robots.txt cached 24 h, honest UA with contact.

## 8. Source registries
- **Hydrus [55]:**
  - URL classes: File, Post, Gallery, Watchable; match on domain, path and parameters; normalise (scheme, sorted parameters, strip surplus). Post/File URLs become a file's "known URLs", and a known URL for a file already in the database or previously deleted skips the fetch.
  - Pipeline: search text → gallery URL → URL class → parser (URLs with priority, tags, hash, timestamp, next page).
  - Subscriptions: initial limit 100, periodic limit 100, stop on reaching already-seen URLs, check interval adapts to posting rate, DEAD after about 180 days of nothing. Watchers go DEAD on 404 or low activity.
  - Import statuses: `successful`, `already in db`, `deleted`, `error`, `ignored`, `skipped`.
  - Default bandwidth: global 5 requests/s and 16 GB/day; per domain 1 request/s and 8 GB/day; subscriptions 1,000 requests/day and 1 GB/day.
- **grab-site [57]:** queue in `wpull.db` with `todo/done/error/in_progress/skipped`; delay, concurrency and ignore patterns editable while a crawl runs.
- **ArchiveBox [56]:** SQLite index, `ONLY_NEW=True` skips known URLs; no per-domain pacing documented.
- **Take:** Hydrus is the closest model; none of these record yield or saturation per site, so that part is ours to build.

## (a) Patterns

| Pattern | Who | Verdict |
|---|---|---|
| Per-site module: URL regex, pace, full-size rule | gallery-dl, Hydrus | Adopt as registry data rows |
| Normalised URL as "seen" key plus known-URL list per file | Hydrus | Adopt alongside the hash |
| Site-ID archive key | gallery-dl, yt-dlp | Adapt: pre-download skip only; the hash stays the truth |
| Distinct "already have" / "previously deleted" / "ignored" statuses | Hydrus | Adopt |
| Stop after reaching seen items; periodic cap; DEAD after idle | Hydrus | Adopt for saturation and dead ends |
| Per-host 1 request/s ceiling plus daily request and byte budgets | Hydrus | Adopt, slower defaults |
| Latency-adaptive delay; errors never speed up | Scrapy, Heritrix | Adopt |
| Tiered suspension by error type | SearXNG | Adopt as circuit breaker |
| Job ID, polling, cursor, expiry | Firecrawl, Apify | Adopt |
| `max_age` cache plus cache-only mode | Firecrawl, Crawl4AI | Adopt; add ETag revalidation |
| Browser impersonation, session cookie acquisition | gallery-dl, SearXNG | Reject (evasion) |
| maxurl as a dependency | — | Reject; rules are code, 7 MB |
| Scraping Google Images | SearXNG | Reject; blocked |

## (b) Top risks
1. **Search scraping gets the home IP flagged.** Use Naver and Brave APIs first; put scraped engines behind per-engine suspension.
2. **Agents retry or parallelise past the pace.** Enforce pacing in the server; return `host_suspended` with `retry_after`; serve repeats from cache.
3. **Full-size rules rot silently.** Store test URLs per rule, verify the rewritten URL's size and type, fall back, record the rule ID in provenance.
4. **Perceptual hash merges different photos** (same stage, same outfit). Skip only on exact hash; perceptual matches only group, never delete.
5. **Frame floods.** Cap per scene and per video; sharpest few; dHash collapse.
6. **Building on dying APIs.** Google CSE ends 2027-01-01; Bing is gone; keep search providers pluggable.
7. **YouTube session limits** (about 300 videos/hour). Flat search only; budget extractions; break on existing.
8. **Agent-supplied URLs and page content** (internal addresses, injected instructions, huge bodies). Address guard, size caps, content returned as data, robots.txt on by default with any operator override recorded.

## (c) URLs read
1. raw.githubusercontent.com/mikf/gallery-dl/master/docs/configuration.rst
2. …/gallery-dl/master/docs/supportedsites.md
3. …/gallery_dl/extractor/pinterest.py
4. …/extractor/weibo.py
5. …/extractor/common.py
6. …/extractor/naverblog.py
7. …/gallery_dl/archive.py
8. …/extractor/__init__.py (plus 404 checks on kpopping.py, asiachan.py)
9. raw.githubusercontent.com/yt-dlp/yt-dlp/master/README.md
10. github.com/yt-dlp/yt-dlp/wiki/Extractors
11. …/yt_dlp/extractor/youtube/_search.py
12. …/yt_dlp/extractor/common.py
13. …/yt_dlp/YoutubeDL.py
14. …/yt_dlp/options.py
15. …/yt_dlp/extractor/youtube/_tab.py
16. raw.githubusercontent.com/searxng/searxng/master/searx/engines/bing_images.py
17. …/engines/naver.py
18. …/engines/yandex.py
19. …/engines/duckduckgo_extra.py
20. …/engines/google_images.py
21. …/engines/duckduckgo.py
22. …/searx/settings.yml
23. github.com/searxng/searxng/issues/5958
24. github.com/searxng/searxng/discussions/5651
25. api.ncloud-docs.com/docs/en/naver-api-hub-search-image
26. api-dashboard.search.brave.com/app/documentation/image-search/get-started
27. api-dashboard.search.brave.com/documentation/pricing
28. developers.google.com/custom-search/v1/overview
29. learn.microsoft.com/en-us/lifecycle/announcements/bing-search-api-retirement
30. github.com/qsniyg/maxurl
31. api.github.com/repos/qsniyg/maxurl and /contents/
32. raw.githubusercontent.com/qsniyg/maxurl/master/src/userscript.ts and sites.txt
33. raw.githubusercontent.com/scrapinghub/extruct/master/README.rst
34. html.spec.whatwg.org/multipage/images.html
35. docs.crawl4ai.com/core/link-media/
36. raw.githubusercontent.com/unclecode/crawl4ai/main/crawl4ai/content_scraping_strategy.py and config.py
37. raw.githubusercontent.com/mozilla/readability/main/Readability.js
38. ffmpeg 8.1.1 bundled `doc/ffmpeg-filters.html` and `ffmpeg -h filter=…`; ffmpeg.org/ffmpeg-codecs.html; ffmpeg.org/ffmpeg.html
39. scenedetect.com/docs/latest/api/detectors.html
40. scenedetect.com/docs/latest/cli.html
41. docs.rs/crate/image_hasher/latest; crates.io/api/v1/crates/{image_hasher,img_hash,imageproc}
42. docs.rs/imageproc/latest/imageproc/filter/fn.laplacian_filter.html
43. idealo.github.io/imagededup/user_guide/finding_duplicates/
44. pyimagesearch.com/2015/09/07/blur-detection-with-opencv/
45. hackerfactor.com/blog/index.php?/archives/529-Kind-of-Like-That.html
46. docs.firecrawl.dev/features/crawl, /features/scrape, /mcp-server, /mcp-server/tools
47. docs.crawl4ai.com/core/cache-modes/ and /advanced/multi-url-crawling/
48. raw.githubusercontent.com/modelcontextprotocol/servers/main/src/fetch/README.md
49. docs.apify.com/api/v2/act-runs-post
50. docs.stagehand.dev/
51. docs.scrapy.org/en/latest/topics/autothrottle.html and /topics/settings.html
52. rfc-editor.org/rfc/rfc9309.html
53. heritrix.readthedocs.io/en/latest/configuring-jobs.html
54. commoncrawl.org/faq
55. hydrusnetwork.github.io/hydrus/: downloader_url_classes, getting_started_subscriptions, getting_started_downloading, getting_started_importing, downloader_parsers, downloader_gugs; raw.githubusercontent.com/hydrusnetwork/hydrus/master/hydrus/client/ClientDefaults.py and ClientConstants.py
56. raw.githubusercontent.com/ArchiveBox/ArchiveBox/dev/README.md
57. raw.githubusercontent.com/ArchiveTeam/grab-site/master/README.md

**Could not read:** developers.naver.com (fetch refused); trac.ffmpeg.org/wiki/Seeking (bot wall); rfc-editor.org/rfc/rfc9110.html and ffmpeg.org/ffmpeg-filters.html (truncated before the needed sections). Firecrawl's per-plan rate limits and Apify's dataset paging were not read.

</topic>
