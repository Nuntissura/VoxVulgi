---
file_id: sourcing-manager-planning-20261203-context-07-older-jobs-tool-census
file_kind: research_digest
updated_at: 2026-12-03
scope: "Helper-tool census of lora_avatar_test_0004, _0005, _0006 (read-only; _0007 excluded)"
method: "Depth-limited filtered listings; docstring/import/argparse/def/URL greps; selective reads. No script was run, no image, video or credential file opened."
---

<topic id="per-job-inventory" summary="Where tools live and how many, per job">

## Per-job inventory

Roots: `D:\Projects\Image_sourcing\lora_avatar_test_000{4,5,6}`.

| Job | Subject / target | Tool locations | Script files | Governance shape (low priority) |
|---|---|---|---|---|
| 0004 | An Yujin, 19,500 stills (15,573 reached) | root `run_*.ps1` (29); `scripts/` (3 py); `identity_review/` (5 py) | **37** (29 ps1 + 8 py) | Flat folder: images, logs, manifests and launchers mixed in the root. State = `presentation_manifest.csv` + `presentation_duplicates.json` (reject ledger, 9 MB) + `TASK_RECORD.md` prose. No lock, no schema. |
| 0005 | Kim Chaewon, 17k–30k stills + task2 events/promo | root only: 28 py + 31 ps1 | **59** | Same flat shape plus "phase N" naming: every phase adds a query txt, a launcher ps1, a `*_latest.json` run stamp, a rejects txt/csv and often a cleanup py. |
| 0006 | Haerin, 19,000 stills + YouTube screen grabs | task dir `task_cwb_isrc_0006_…/`: `scripts/` (18 py), `task_tools/scripts/` (2 py), `tests/` (8 py), `assistant_workspace/scratch/` (88 py + 18 captured site JS bundles) | **116 py** | Schema-governed: topology/rules/requirements/state YAML, 20 JSON schemas, lanes (`intake/raw|accepted|rejected|pending`), `media_items.jsonl` (120 MB), `run_state_lock.json`, failure/approach/insight logs. Canonical tools exist, yet 76% of scripts are still scratch one-offs. |

**Total: 212 authored script files** (60 ps1, 152 py), plus 18 downloaded JS bundles kept for reverse-engineering one fan site.

Headline: 0006 has proper import/review primitives (`scripts/`), and agents still wrote 88 scratch scripts around them, because discovery (which URLs, which queries, which article ids) had no primitive at all.

</topic>

<topic id="census-table" summary="Consolidated functional census across the three jobs">

## The census

Counts are files whose main job is that category. Monolith collectors implement many categories internally and are counted once.

| # | Category | Files | Representative files (job) | What it does | In → out | Libraries / external |
|---|---|---:|---|---|---|---|
| A | Run launcher / parameter wrapper | 60 | `run_12000_yujin_broad_no_kpopping_loose_resume.ps1`, `run_19500_pass7_xjina_deep.ps1` (0004); `run_phase24_chaewon_source_pages_events.ps1`, `run_phase32_discovery.ps1` (0005) | Calls one collector with a fixed flag list; timestamps log/err; some write pid + `*_latest.json` and skip when target met | flags → log, err, pid, state json | PowerShell, `Start-Process -WindowStyle Hidden` |
| B | Monolithic collector (discover → download → gate → dedupe → name → manifest) | 5 | `yujin_large_batch_asset_system.py` 155 KB (0004); `leeseo_presentation_asset_system.py` (copied into 0004 and 0005); `leeseo_large_batch_…`, `chaewon_large_batch_…` (0005) | ~55 CLI flags; per-source crawlers toggled by `--skip-*` / `--include-*`; resume from manifest; checkpoint | aliases, limits, thresholds → images + manifest csv + reject json | requests, PIL, cv2 Haar, hashlib, ThreadPoolExecutor |
| C | Search-result harvesting (standalone) | 21 | Naver ×15: `naver_image_scraper.py`, `naver_source_original_miner.py` (0005), `fetch_naver_v3.py`, `fetch_naver_round4_2026-05-19.py`, `fetch_naver_sourcepage_prefilter_2026-05-22.py` (0006). Bing ×2: `phase24_source_page_miner.py` (0005), `bing_image_collect.py` (0006). Yandex ×2, Daum ×1, DDG ×1 (0006) | Query list → engine HTML/JSON → image URL + source page URL (+ declared dims) | queries → candidate json/csv | urllib / requests, regex |
| D | Gallery / press / editorial page crawl → image URL list | 53 | `fetch_kpopping_galleries.py … 20.py`, `fetch_xports_new.py … 6.py`, `fetch_newsen_articles.py`, `fetch_osen_dispatch.py`, `fetch_starnews.py`, `fetch_thefact.py`, `fetch_topstar_new2.py`, `fetch_heraldpop.py`, `fetch_editorial_pages_*`, `convert_haerin_network_*.py` (0006); `ptkorea_chaewon_scraper.py`, `chaewon_direct_galleries.py` (0005) | Hardcoded slug / article-id / URL list → fetch page → regex host-specific image URLs → json | id list → `[{image_url,page_url}]` | urllib, regex |
| E | Social / fan-platform fetch | 6 standalone (+ in B) | `fetch_tumblr_haerin_blogs.py`, `fetch_pinterest_haerin*.py`, `fetch_duitang_new_kw.py`, `fetch_lofter_haerin.py`, `fetch_fandom_haerin_api_2026-05-22.py` (0006). In B (0004): X via reader proxy, Reddit JSON, fxtwitter, Fandom/Wikimedia API | Tag/keyword/handle → post pages or JSON API → media URLs | handles, tags, keywords → candidates | urllib, public JSON endpoints |
| F | Import / download with gates | 6 | `direct_image_import.py`, `parallel_image_import.py`, `kpopping_import.py`, `task_tools/scripts/haerin_network_import.py` (0006); `recover_below_mindim.py`, `phase18_ptkorea_face70_recovery.py` (0005) | Download → decode → min short side → sha256 exact dedupe → aHash → canonical name → lane + record | candidate json (+offset/limit) → files + jsonl records | requests, PIL, hashlib |
| G | Candidate filtering / pre-import dedupe / prioritising | 5 | `dedupe_candidates.py`, `filter_candidates.py`, `filter_strict.py`, `filter_strict_v2.py`, `prioritize_multilingual_candidates_2026-05-21.py` (0006) | Drop already-seen URLs, junk hosts; require identity token; rank by host | candidate json + seen set (pickle) → filtered json | stdlib |
| H | Contact sheets / montages | 8 (+2 mixed) | `create_contacts_and_ledger.py`, `make_contacts_strict.py`, `make_contacts_new_samples.py` (0004); `force_contact_sheet.py`, `task2_contact_sheets.py`, `task2_contact_sheets_hires.py` (0005); `make_raw_contact_sheets.py`, `make_live_accepted_audit_sheets.py` (0006) | Grid of labelled thumbnails per index range or lane | folder/lane, range, grid, thumb size → jpg sheets + manifest | PIL |
| I | Review decision apply / lane moves | 17 (+2 mixed) | `reject_batch.py` (0004); `reject_wrong_identity.py`, `phase12_full_review_cleanup.py`, `phase19_review_cleanup.py`, `review_reject_cleanup.py`, `task2_reject_mover.py`, `restore_hat_rejects.py`, `leeseo_review_tool.py`, `chaewon_review_decision_tool.py` (0005); `review_accept.py`, `review_reject.py`, `review_screen_grabs.py`, `bulk_accept_chunked.py` (0006) | Index set + reason → move files, rewrite manifest, append ledger, update summary/docs | indices (inline constant, txt, csv, or `--sequence`) → moved files + ledger rows | shutil, csv, json |
| J | Ledger repair / merge / reconcile | 7 | `fix_ledger_rejections.py`, `merge_review_ledger.py` (0004); `reconcile_missing_raw_records.py`, `dedupe_media_items.py`, `dedupe_smart.py`, `fix_orphan_raw.py`, `fix_orphan_accepted.py` (0006) | Make records match files after partial moves; drop duplicate records; recount | ledger + lane folders → repaired ledger + counts | stdlib, PIL, hashlib |
| K | Face presence / size screen | 2 (+ in B, F-video) | `face_screen_raw.py` (scratch and `scripts/` copies, 0006) | Haar frontal + profile cascades; flag no-face / face < 90 px | lane → verdict list | cv2 |
| L | Visual review aid | 1 | `crop_ui_review_candidates.py` (0005) | Crops for close inspection | indices → crops | PIL |
| M | Video search / index | 4 | `screen_grab_search_youtube.py`, `screen_grab_video_index_v2.py`, `yt_search_round2/3_2026-05-19.py` (0006) | `ytsearch` queries in 5–7 languages; title + duration filter | queries → video candidate json | yt_dlp |
| N | Video download | 1 | `screen_grab_download.py` (0006) | URL list → mp4 ≥1080p, progress jsonl | urls json/txt → videos + log | yt_dlp, optional browser cookies, POT provider, JS runtime |
| O | Frame extraction | 2 | `screen_grab_extract.py`, `screen_grab_extract_v2.py` (0006) | Sample frames, sharpness, face(+eye), pHash dedupe, per-video cap | video → jpg frames + items jsonl | ffmpeg, ffprobe, cv2, imagehash |
| P | Source registry / matrix | 1 | `screen_grab_source_matrix.py` (0006) | Per-video channel/language/tag rows + diversity index | items jsonl → matrix jsonl | stdlib |
| Q | State / governance writers | 3 | `refresh_start_here.py`, `update_continuation_governance.py`, `update_review_correction_governance.py` (0006) | Rewrite status doc and rule records under lock | state → md / jsonl | stdlib |
| R | Tests | 8 | `tests/test_*.py` (0006 only) | Unit tests for 6 canonical scripts | — | pytest |

Categories asked about but **not found as tools** in the files inspected: dedicated Instagram, TikTok, Weibo or Bilibili fetchers (they appear only as `site:` query targets and host filters); Wayback or other archive lookups; browser automation (Playwright/Selenium); gallery-dl; exiftool; SQLite; identity face-match (embedding) — only face *presence* via Haar; timeline/event index building; reply/quote/repost expansion (the X path follows profile → status links only). One cross-job grep for these terms timed out before finishing, so "not found" means not found in the files listed in this digest.

</topic>

<topic id="duplication-analysis" summary="Near-identical re-implementations and numbered one-offs">

## Duplication analysis

| Category | Re-implementations | Concrete evidence |
|---|---|---|
| A launchers | 60 files, one template | 0004: 29 wrappers differ only in `--target-count` (100/8000/12000/17000/19000/19500), `--query-offset`, `--skip-*` set, face thresholds, `--retry-reject-reason-prefixes`. `run_19500_pass2 … pass8` (2026-05-08 14:34 → 22:45) is one command re-saved seven times. 0005: `run_phase29/30/31/32_discovery.ps1` differ in the query-file name and `--max-source-pages`. |
| D kpopping gallery fetch | 26 files | `fetch_kpopping_galleries.py` … `fetch_kpopping_galleries20.py`, written 2026-05-07 07:00 → 2026-05-08 06:07, files 1–18 within four hours on 05-07. Files 1, 9 and 20 opened: identical headers, regex, 1.0 s / 2.0 s sleeps; only the `GALLERIES` slug list and the output name `…_batch{N}.json` change. The canonical `scripts/kpopping_import.py --album-page` already existed. |
| D press article fetch | 19 files, one shape | `fetch_xports_new.py … 6.py` (ids list + `image.xportsnews.com/…/upload/article/` regex); `fetch_newsen_articles.py` → `build_newsen_sequential.py` → `fetch_newsen_round7_2026-05-21.py`; `fetch_osen_dispatch.py` → `fetch_osen_new2.py`. Same loop, different host regex and id list. |
| C Naver image search | 15 files | 0005 `naver_image_scraper.py` (05-05) → `naver_source_original_miner.py` (05-06); 0006 `fetch_naver_image_search.py` → `_v2` → `_v3` (05-08) → `_concert_fansign`, `_brand_magazine`, `_extension2` → `_round_2026-05-19`, `_master`, `_round3`, `_round4` → `fetch_fresh_naver_primary_2026-05-22_round3.py`, `fetch_naver_sourcepage_prefilter_2026-05-22.py`. From v3 on, the differences are `QUERIES`, pages per query, a total cap and drop/priority host lists. |
| I review-decision apply | 19 files | 0005 `phase12_full_review_cleanup.py` (591 lines), `phase12_deep_…`, `phase13_rest_…`, `phase19_…`, `phase23_…` share `sample_index/read_csv/move_rejects/sync_manifests/update_review_summary`; the generic `review_reject_cleanup.py` (argparse) arrived last (05-06). 0004 `reject_batch.py` embeds ~470 lines of reject indices as a Python set. About 30 `task2_rejects_pass*.csv` files feed one mover. |
| H contact sheets | 10 files | Three in 0004 sharing a `build_sheet` function (`make_contacts_strict.py`: 8×5 grid, 320×180 thumbs as constants), three in 0005, two in 0006; `make_contact_sheet` is re-implemented again inside `phase27_…` and `phase29_…`. |
| J ledger repair | 7 files | `dedupe_media_items.py` (05-07) → `dedupe_smart.py` (05-08); `fix_orphan_raw.py` → `fix_orphan_accepted.py` (lane name is the only real difference). |
| B collectors | 5 files | The Leeseo collector was copied and re-subjected per person (Leeseo → Chaewon → Yujin). Its docstring says it is "intentionally separate" so query terms are not inherited; subject aliases, wrong-identity token lists and seed URL lists (about 118 kpopping URLs) are inline constants. |
| Shared helpers | 9–14 copies each | `utc_now`, `read_json`, `write_json_atomic`, `append_jsonl`, `acquire_lock`, `release_lock`, `recompute_counts` are redefined in most 0006 `scripts/*.py`; `average_hash` exists in three forms. |

Numbered or dated one-offs that are one script with different constants: `fetch_kpopping_galleries{,2..20}`, `fetch_xports_new{,2..6}`, `fetch_naver_*round*`, `yt_search_round{2,3}`, `fetch_editorial_pages{,_round2}`, `…_round3…_round7_2026-05-21`, `run_19500_pass{2..8}`, `run_phase{2..32}_*`, `phase{12,13,19,23}_*_cleanup`.

Not opened individually (classified from filename, size, docstring line, imports and hosts): kpopping galleries 2–8 and 10–19, xports 1, 2, 4–6, most Naver rounds.

</topic>

<topic id="varying-parameters" summary="Values that changed between copies; arguments of future primitives">

## Parameters that varied between copies

| Group | Parameters observed |
|---|---|
| Identity | subject, group, alias list (multi-script: Latin, Hangul, Kana, Hanzi, Thai, Cyrillic), strong-alias subset, wrong-identity tokens (same-name people, co-members), token-boundary rule |
| Query plan | query list or file, language set, `site:` targets, event/brand/date terms, plan mode (`full`/`compact`/`x_handle_only`), per-language cap, per-handle cap, offset, max queries |
| Search | engine, per-query limit, pages per query, size filter, total cap, attempts, timeout, consecutive-failure cut-off |
| Source lists | gallery slugs, article ids/uids, page URLs, account handles (inline, CLI or file), subreddits, tags, blog names, sitemap page range, page ranges (e.g. pages 913–952) |
| Per-source limits | page limit, sitemap limit, statuses per handle (3 → 30 → 200), crawl workers, title include/exclude regex |
| Fetch | workers (1–17), sleep between requests (0.02–3 s), headers profile, referer, attempts (1–3), connect/read timeout |
| Gates | min short side (1080), min face side (60–90 px), face/short-side ratio (0.10–0.70), face area ratio (0.001–0.06), max pixels (45 MP), sharpness min, near-duplicate threshold (aHash ≤2; pHash ≤8 for frames), allow near-dupes, allow higher-resolution near-dupes |
| Retry policy | reject-reason prefixes to reconsider, reuse cached candidates, discover-only |
| Output | target dir, output prefix / canonical name pattern, target count, category/lane, source family label, input offset/limit, checkpoint interval |
| Review | index/sequence spec, from-lane, reject category, reason, sheet grid, thumb size, per-sheet count, lane or range |
| Video | search queries, max per query, duration window (60–1800 s), min height, sample interval (2 s), frames-per-video cap (200/400), require eyes, cookies source, POT provider URL, JS runtime |

</topic>

<topic id="proposed-primitives" summary="23 primitives to replace the 212 scripts">

## Proposed primitive set

N = needs network. L = local file/DB only.

| # | Primitive | Purpose | Key parameters | Replaces | Net |
|---|---|---|---|---|---|
| 1 | `subject.profile` | Stored aliases, wrong-identity tokens, boundary rules per subject | subject id, alias sets | inline constants in B, C, D, G | L |
| 2 | `query.plan` | Build/dedupe a query list from templates × languages × sites × handles | profile, mode, caps, offset, extra file | `make_query_plan`, 20+ `*_queries_utf8.txt` | L |
| 3 | `search.images` | Run queries on an engine adapter, return image URL + page URL + declared size | engine, queries, pages, size filter, caps, failure cut-off | C (21) + search parts of B | N |
| 4 | `search.videos` | Video search with title/duration filter | queries, max per query, duration window | M (4) | N |
| 5 | `site.enumerate` | List page URLs from sitemap, MediaWiki API, WordPress REST, tag/index pagination | site rule id, pattern, range | sitemap/index crawlers in B, D | N |
| 6 | `page.fetch` | Fetch and cache pages by URL/id list with a host header profile | url or id list, host profile, delay, workers | fetch loop of D (53) | N |
| 7 | `page.extract_media` | Extract media URLs from cached HTML using a host rule or generic attr/srcset/meta scan | host rule id, context window, max per page | regex half of D, `extract_attr_urls` | L |
| 8 | `social.fetch_posts` | Account/tag/keyword → posts → media, per platform adapter | platform, handles/tags, depth per handle, page limit | E (6) + X/Reddit paths in B | N |
| 9 | `media.resolve_original` | Rewrite a media URL to its largest variant using a data rule table | url, rule table | `normalize_x_media_url`, `upgrade_variants`, `expand_image_variants`, size-suffix strippers | L |
| 10 | `media.probe` | HEAD / sequential-suffix existence check, declared size | url or template, range, stop-at-gap | `build_newsen_sequential`, starnews `_n` probing | N |
| 11 | `candidates.filter` | Drop seen URLs, denied hosts; require identity token; rank by host value | candidate set, seen index, allow/deny hosts, min declared size | G (5), blocked-source checks | L |
| 12 | `media.download` | Parallel download with retry/backoff, atomic write, resumable offset | candidates, workers, attempts, timeouts, offset/limit | F download step | N |
| 13 | `media.gate` | Decode, dimensions, max pixels, sharpness, face presence/size, sha256, perceptual hash | thresholds | gates in B, F, K (2) | L |
| 14 | `media.dedupe` | Exact + near-duplicate decision, optional resolution upgrade | threshold, upgrade policy | dedupe in B, F, O | L |
| 15 | `media.import` | Canonical name, lane placement, ledger record, source record, in one transaction | lane, source family, name pattern | F (6) | L |
| 16 | `lane.move` | Accept/reject/restore by sequence spec with reason; preflight all, then move, then commit | sequences, from/to lane, category, reason | I (17+2), `restore_hat_rejects` | L |
| 17 | `review.queue` | Select unreviewed items, record decisions, promote passes | lane, range, decision | review tools in I | L |
| 18 | `sheet.build` | Contact sheets for lane/range/selection | grid, thumb size, labels, resumable | H (8+2), L | L |
| 19 | `ledger.reconcile` | Files ↔ records repair, orphan adoption, duplicate records, recount | lane set, dry-run | J (7) | L |
| 20 | `video.download` | Download listed videos with quality floor and auth options | urls, min height, cookies source, provider URL | N (1) | N |
| 21 | `video.extract_frames` | Sample, filter, dedupe frames with per-video cap | interval, short side, sharpness, face, pHash distance, cap | O (2) | L |
| 22 | `source.registry` | Per-source yield, saturation, dead-end, block status; diversity matrix | source id, run result | P, `NEW_APPROACHES_LOG.md`, approach log | L |
| 23 | `run.submit` / `run.status` | Background run of any primitive with parameters, log, heartbeat, counters, target check | primitive, params, target | A (60), pid/meta/`*_latest.json`, lock helpers, Q | L |

With 3, 5, 6, 7, 8 as adapters over data-defined site rules, the 26 kpopping, 19 press and 15 Naver scripts become a single call each with a different list.

</topic>

<topic id="site-knowledge" summary="Source knowledge worth storing as data rather than code">

## Site and source knowledge to keep as data

**Original-resolution URL rules**

| Host | Rule | Where seen |
|---|---|---|
| `pbs.twimg.com/media/…` | set `format=<jpg|png|webp>&name=orig` (fallback `name=large`) | 0004 `normalize_x_media_url`; 0005 `canonicalize_twimg`, `upgrade_variants` |
| `i.pinimg.com/<NNNx>/aa/bb/cc/file` | replace size segment with `/originals/`; pin JSON size keys tried in order `orig, 736x, 474x, 236x` | 0005 miner; 0006 pinterest fetch |
| `*.pstatic.net` (Naver) | try without query, then `type=w1200`, `type=w2`; `search.pstatic.net/sunny/?src=<url>` → decode `src` | 0005 `upgrade_variants`, `clean_url` |
| WordPress uploads | strip `-<W>x<H>` before the extension; the same suffix gives declared size | 0004 dbkpop helpers; 0005 `expand_image_variants` |
| Korean news CDNs | strip `/mb_` and `/thumb_` filename prefixes | 0005 `expand_image_variants` |
| kpopping | page embeds `"albumImages":[…"src":…]`; rewrite `kpopping.com/documents/` → `legacy.kpopping.com/`; also `/kpics/20YY/MM/…` → `cdn.kpopping.com/kpics/…`; skip `thumb`/`icon` | 0006 `kpopping_import.extract_urls`; 0004 collector |
| newsen | `photo.newsen.com/news_photo/YYYY/MM/DD/<uid>_<n>.jpg`, date = first 8 digits of uid, probe n=1..20, stop at first gap | 0006 `build_newsen_sequential.py` |
| starnews | `thumb.mtstarnews.com/06/YYYY/MM/<article>_<n>.jpg`; strip `/cdn-cgi/image/<opts>/` | 0006 `fetch_starnews.py` |
| xportsnews | keep `image.xportsnews.com/contents/images/upload/article/…`, drop `thm_` | 0006 `fetch_xports_new3.py` |
| uhdpaper | variants `-pc-4k`, `-phone-hd` etc. are one image; choose highest | 0004 collector |
| reddit | prefer `i.redd.it`; preview URLs keep only `width, format, auto, s`; gallery order from `gallery_data`, sizes from `media_metadata.s` | 0004 collector |
| MediaWiki (Fandom, Commons) | `list=allimages&aiprop=size|url&ailimit=500` with continuation; `prop=imageinfo&iiprop=url|size` in title chunks of 10 (long titles cause HTTP 400) | 0004/0005 collector |
| Lofter | post photo fields tried in order `orign, bigUrl, url`; strip resize params | 0006 `fetch_lofter_haerin.py` |

**Working discovery shapes**

- Bing images async endpoint with a large-size filter, 35 per page, next offset read from the response; tile metadata gives image URL, title, width, height. Redirect links are base64 after an `a1` prefix.
- Naver image search (`where=image`, 50 per page): regex `originalUrl`, with source page in `cntsUrl`; keep only rows exposing a source page and ≥1080 declared size. Reported yield: 6,167 hits → 2,715 after filters → 588 passing gates.
- DuckDuckGo: fetch token from the HTML page, then the JSON image endpoint with a large-size filter.
- Yandex: `itype=photo`, `isize=large`. Daum: `data-original-src`.
- X without login: public reader proxy over profile and status pages, then extract `pbs.twimg.com/media` URLs; a public tweet-JSON mirror for status ids found in Reddit posts. Depth per handle is the main lever (3 → 200).
- Reddit: subreddit `search.json` with `restrict_sr=1`, both `sort=new` and `sort=top&t=all`, `limit=100`, `after` paging.
- kpopping sitemap: `sitemap.xml?type=kpics&page=N`; slug match must use token boundaries.
- YouTube: `ytsearch` in KR/EN/JA/ZH/TH/ID/ES; Korean fancam terms returned 17–24 hits per query; title must carry both subject and fancam/concert markers.
- Generic source page: `og:image` / `twitter:image` meta, `src`, `data-src`, `data-original`, `data-lazy-src`, `srcset`, then any image-extension URL; accept an image only if target tokens occur within a 900-character context window; max 24 images per page.

**Header conventions (no secrets involved)**: Fandom MediaWiki rejects rich browser header sets with 403, so the retry rotates minimal agents (none, python-requests, curl, a minimal Mozilla string). Korean sites get a desktop Chrome agent with `Accept-Language: ko-KR,…` and a same-site Referer. Reddit and Commons get a descriptive tool agent. Image hosts get an image `Accept` plus the article site as Referer.

**Pacing constants seen**: 0.25–0.5 s (Naver), 1.0 s ok / 2.0 s after error (kpopping), 0.2 s between HEAD probes, 0.15 s (Reddit pages), 0.05–0.08 s (reader proxy), 1.5–3 s (Pinterest, heraldpop), request timeouts 12–20 s, DDG 4 s with 1 attempt and a 20–25 consecutive-failure cut-off.

**Known dead ends and saturation**

| Source | Finding | Evidence |
|---|---|---|
| DuckDuckGo | IP-level block after heavy use; later 403 | 0005 `TASK_RECORD.md` line 129; 0006 approach log `daum_ddg_bing_search_dead` |
| Daum | markup changed, 16 records | same entry |
| Bing `site:twitter.com` | operator ignored, unrelated results | same entry |
| Broad Bing source-page mining | 1 record per 600 pages until target tokens were required | 0005 `NEW_APPROACHES_LOG.md` |
| theqoo, nemopan, dvdprime | fetch-blocked host list | 0005 `naver_source_original_miner.py` |
| dbkpop | timeouts, no useful images | 0004 `TASK_RECORD.md` line 270 |
| asiachan | rate-limits from about page 15; two hostnames exist; filename tagging is reliable | 0005 `NEW_APPROACHES_LOG.md` |
| wallpapercave | 1 unique image | same |
| kpopping (late) | 1,459 of 1,500 exact-hash duplicates: galleries reuse images across slugs | 0006 approach log `kpopping_v2_sha_saturated` |
| Fan-site static CDN | unseen rows later returned access-denied | 0006 approach log 2026-05-22 |
| Pinterest in Naver results | about 30% of hits; must be host-filtered before import | 0006 approach log |
| Same-name contamination | "chaerin" matched "haerin" (38 wrong downloads); other-Yujin / other-Chaewon token lists | 0006 approach log; 0004/0005 constants |

</topic>

<topic id="failure-evidence" summary="Failures visible in tool code and adjacent logs">

## Failure evidence

| Failure | Evidence | Workaround used | Implication |
|---|---|---|---|
| HTTP 403 | Header-rotation retry in `get_with_retry` (0004/0005) | rotate agents, default 3 attempts (callers pass 1–2) | per-host header profiles |
| 429 / rate limit | Reddit listing 429 (0004 `TASK_RECORD.md` line 354); asiachan; DDG ban | none besides skip flags | adaptive backoff, per-host budget |
| Error volume | 7,575 lines matching 429/403/timeout patterns in `phase24_source_page.log`, 361 in `phase11_naver_source.log`, 56 in `phase12_ptkorea.log` (0005; pattern count, not parsed by status) | none | record status per request, not log text |
| YouTube bot wall | "Sign in to confirm you're not a bot" after 133 videos, 163 errors; then a JS challenge blocked all downloads | browser cookies + local token-provider container + explicit JS runtime; provider answered on `localhost` but not `127.0.0.1` | video download needs a managed auth/solver dependency check |
| Console encoding crash | downloader crashed on Korean labels under cp1252 stdout | `reconfigure(utf-8)` copied into many scripts | UTF-8 everywhere |
| Garbled logs | 0004 prune logs show spaced-out characters (mixed UTF-16 appended to a UTF-8 file by shell redirection) | none | primitives own their log files |
| Shell timeouts | inline Xports and TopStar crawls exceeded the foreground limit; saved HTML was salvaged (0006 failure log rows 3–4) | smaller batches | background runs with checkpoints |
| Stale lock | lock active with dead pid three times (failure log rows 5, 10, 11); `PermissionError` WinError 5 on atomic replace of the lock during heartbeat (`kpopping_combined_import2.err`) | verify pid, release manually; retry replace 10× | lock with pid + heartbeat + automatic stale recovery |
| Files moved, ledger stale | review scripts moved files before the ledger rewrite; a range with gaps failed mid-loop (65 files); WinError 5 on replace (rows 6–8) | `reconcile_missing_raw_records.py`, logged 23 times in the insights log (6 with repairs) | preflight, journal, then commit |
| Partial import | `shutil.copy2` WinError 87 mid-run (row 9) | write verified bytes directly | transactional import |
| CLI misuse | one `--sequence` followed by bare integers; nine bad items accepted (row 1) | patched script | typed parameters |
| Flag semantics | `--max-queries 0` meant "full plan", not "none" (0004 `new_approaches_log.md`) | new `--skip-search` | explicit enums |
| Silent death of runs | discovery pids found dead later (0005 log); 177 `.err` files beside 182 logs in 0004; "only collected N … rerun to continue" reported as a shell error | manual restart wrappers | run status with exit reason |
| Ledger bloat | reject ledgers of 9 MB (0004) and 45 MB (0005) JSON rewritten whole; `media_items.jsonl` 120 MB rewritten on each move (0006) | none | indexed store instead of whole-file rewrite |
| Saturation loops | passes 4–8 in 0004 produced 0–3 accepts each | new wrapper per pass | registry-driven stop rule |
| Portability | hardcoded interpreter path and task directory in 0004 wrappers and `reject_batch.py`; `.meta` files show the job once lived under another repo | none | relative roots only |

</topic>

<topic id="not-inspected" summary="Limits of this census">

## Not inspected

- `lora_avatar_test_0007` (out of scope), all image and video files, any cookie/token/credential file, `.git` contents, `__pycache__`.
- Not opened: `presentation_duplicates.json`, manifests and discovery CSVs, `media_items.jsonl`, `media_events.jsonl`, `source_expansion_matrix.jsonl`, the 0006 YAML contracts and schemas (names only), the four handoff files, the saved HTML/XML under `runs/` and scratch, the 18 captured JS bundles, the 0006 tests' bodies.
- 0004 and 0005 `TASK_RECORD.md` were grepped for failure terms, not read in full; several matching lines were too long to display.
- Many scratch scripts were classified from name, size, docstring line, imports and hosts rather than a full read (see the duplication topic for which were opened).
- No script was executed; behaviour statements come from code and logs, not from runs.

</topic>
