---
file_id: sourcing-manager-planning-20261203-round-2-acquisition
file_kind: research_report
updated_at: 2026-12-03
role: acquisition_and_sources
round: 2
authority: none (planning input)
---

<topic id="what-changed" summary="Changes since round 1">

# What changed since round 1

1. **Version one fetches through the existing image crawler only.** gallery-dl, frames, search engines, archive lookups, web calendar seeding, perceptual hashing, learned profiles and the `governor` crate are all "later" (L1, L9).
2. **No signed-in fetching for sourcing in version one.** The existing archivers keep their sign-ins untouched.
3. **No automatic speed-up, no numbered-file probing.** Both dropped (red team 4).
4. **The round 1 "one host gate" claim is corrected.** It cannot pace YouTube, Instagram or TikTok per request: that work runs inside child tools (V4). Version one avoids the problem by never sending provider hosts through the crawler.
5. **Five verified defects in today's crawler** must be fixed inside the Milestone 2 slice (section "crawler-gaps").
6. **A blocked source is detected by a control page**, so "empty" is only believed when the control still works (L3).
7. **A private-address guard is specified**, and a ready-made address table exists in the asset repository (V11).
8. **The account and home-connection risk is stated plainly** (L12).

</topic>

<topic id="v4-existing-pacing" summary="V4 verified: how the three provider lanes pace today">

# V4. How the provider lanes pace today (read in source)

| Mechanism | Where | What it does |
|---|---|---|
| Track budgets | `jobs.rs:186-194` | 1 running job per track (image archive 1, other video 2) |
| yt-dlp flags per track | `config.rs:789-866`, `jobs.rs:6028-6086` | YouTube single 5 s + up to 10 s, `--sleep-requests 2`, 1 fragment; YouTube recurring 10 + 5, 3, 1; Instagram single 1 s / 1 s; Instagram recurring 3 s, 4M rate cap; TikTok single 0 / 0; TikTok recurring 2 s, 6M |
| YouTube start gate | `surreal_parity_runtime_settings.rs:322-374`, `surreal_trial_workers.rs:908-943` | In memory; spaces download starts by the track's interval, alternates the two tracks, remainder saved across restarts |
| YouTube refresh | `surreal_trial_workers.rs:34, 849-859` | One at a time, 5 s from any download start |
| YouTube cooldown | `youtube_protection.rs:14-38` | One durable row per (provider, sign-in fingerprint, runtime epoch); 1 h doubling to 6 h; shared by download and listing |
| Rate-limit retry | `jobs.rs:233-235` | 2 retries, 20–60 s |
| Instagram | `jobs/surreal_instagram.rs:372-397` | One provider process at a time (static mutex). Pacing inside the Python tool: NOT_INSPECTED |
| TikTok listing | `jobs/surreal_tiktok.rs:152` | Fixed `--sleep-requests 2` |
| Lane claim | `surreal_trial_workers.rs:698-739, 821-861` | Kinds and tracks are hard-coded per lane |

**Can one host gate cover them?** Not per request. VoxVulgi sees starts and outcomes, not the requests inside yt-dlp or the Instagram tool. A shared gate can cover two points only: admission ("may a job for this host and account start now") and the hold state. Both need edits in `claim_within_budget` and `run_job`, files the open packets touch. The YouTube gate and cooldown are YouTube-typed, not general.

**Decision for version one (answers T5):** leave the three lanes alone. The Sourcebook enqueue path refuses YouTube, Instagram and TikTok hosts, so the crawler can never double their load. Existing subscriptions on official accounts are linked to subjects as library items, with no new fetch. A shared admission gate is a later packet, after WP-0353 and WP-0354 close.

Observation for the lead, not a change request: TikTok single runs with no pause and Instagram single with 1 s. Sourcebook must not queue bulk work into those lanes until that is revisited.

</topic>

<topic id="crawler-gaps" summary="Verified gaps in the existing image crawler">

# Verified gaps in the existing crawler (`image_batch.rs`)

| # | Finding | Line | Fix inside the Milestone 2 slice |
|---|---|---|---|
| 1 | The only pause is between pages. Images on a page are fetched back to back, with up to several variants each | `:427-511`, `:530` | Pause before every request, per host |
| 2 | A page answering 403 or 429 is skipped with `continue`, which also skips the pause. A blocked site is hit faster | `:389-392` | Any block signal stops the job and writes a hold |
| 3 | Redirects are followed (client default 10) except in fixture mode | `:306-315` | Redirects off; each hop is a new checked request |
| 4 | The sign-in cookie is attached to every request, including image URLs on other hosts | `:1634`, `:2026-2038` | Sourcing runs send no cookie; later, cookies bound to profile hosts |
| 5 | No private-address check outside fixture mode | `:2041-2045` | Guard below |
| 6 | Images are checked by their first bytes only; no declared-length or end-of-file check found | `:1836-1844` | Length and full-decode check (runtime role owns it) |

Useful as is: URL identity is checked before download (`admit_candidate` `:1584`, `admit_variant` `:1629`), so known pictures cost no image request. If adoption registers the old ledgers' `direct_url` values (8,623 of 8,626 rows) as known URLs, a saturated site costs page requests only.

</topic>

<topic id="vv-runs-alone" summary="L2: mechanical work per source family">

# L2. What VoxVulgi runs by itself, per source family

| Family | VoxVulgi alone | Agent (judgement) | Version one |
|---|---|---|---|
| official | Existing subscriptions; official site gallery walk | Find the official accounts and sites | Link existing library items only |
| partner, press | Extract pages from a supplied link list | Find the pages for an event; is it this person | Yes |
| aggregator | Sitemap walk, gallery listing, wiki file list, to the end | Confirm a look-alike name | Yes |
| fansite, fan_account | Walk an account end to end | Find accounts; dedicated or mixed | No: shown as waiting for the sign-in decision |
| community | Walk a board search | Read threads | No: needs a code adapter |

</topic>

<topic id="milestone-2-slice" summary="Three first sources, pacing and arithmetic">

# Milestone 2 slice

**Three sources first, by the tool census**

1. **kpopping** (aggregator): 26 near-identical scripts. VoxVulgi can list it alone through the sitemap. Its known saturation (1,459 of 1,500 duplicates) proves "nothing new" honestly. Caveat: it answered 403 to one automated fetch on 2026-12-03, so the control page runs first; if refused, the cell shows blocked.
2. **Korean press article pages**, one profile shape, Xportsnews first (6 scripts), then Newsen and OSEN (19 scripts in all). Agent supplies article links; VoxVulgi extracts. Dates sit in the URLs.
3. **Fandom wiki file list** through the official MediaWiki API with continuation (used in three old jobs). A true end of list and the safest live canary. Fandom rejects rich browser headers (census), so the header profile is data.

Not first: Naver image search (15 scripts, but search engines carry the highest home-address risk and need a design for control queries), X (sign-in), DCInside (25 scripts in job 0007; needs its own adapter and the truncated-download check).

Site knowledge: three shipped profiles as plain data. No learned row, no proposed profiles.

**Pacing for version one (replaces the round 1 table for this slice)**

- One crawl at a time (the track budget is already 1), so one connection in total.
- Page host: one request per 2 s ± 30%. Image host: one per 1 s.
- Daily caps per host: 2,000 pages, 5,000 images. The count is reserved before the request, saved every 50 requests; after a crash the unsaved window counts as used.
- Any block signal: job stops, host held 1 h, doubling to 24 h. `Retry-After` wins when present. The first request after a hold is the control page.
- More than 20% missing-file answers in 50 image requests counts as a block signal.

**Arithmetic (L4). Formula: pages × 2 s + images × 1 s. Counts marked * are assumptions.**

| Work | Requests | Time | Cap hit? |
|---|---|---|---|
| kpopping, one subject: 120 galleries (old collector held about 118), 20 images each* | 120 + 2,400 | about 45 min | No |
| kpopping sitemap, once per site, reused by every subject: 1,000 pages* | 1,000 | about 35 min | No |
| Press, one event, one outlet: 30 articles*, 3 images each* | 30 + 90 | under 3 min | No |
| Press, whole back catalogue, one outlet: 456 events | 13,680 pages | 7.6 h of fetching, spread over 7 days | Yes, pages |
| Fandom, 5,000 files* | 10 + 5,000 | about 85 min | At the cap |

One cell closes in minutes to an hour. One subject across the three sources takes about a week in the background, limited by the daily page cap, not by agents. The months in the red team's arithmetic came from search-driven cells, which are not in version one.

</topic>

<topic id="soft-block-detection" summary="How a blocked source is told apart from an empty one">

# Soft-block detection (L3)

A source is "walked, nothing new" only if all of these held during the walk. Otherwise the result is "waiting", with the reason.

1. **Control page.** Each profile names one page known to yield at least N pictures. It is fetched before the walk and again whenever a listing ends or returns nothing. Control fails: blocked. Cost: one or two requests per walk.
2. **Shape marker.** Each profile names a marker every listing page carries (for example the embedded picture list key). A 200 page without it is "site changed or blocked", never "empty".
3. **Status.** 401, 403, 429, 503.
4. **Redirect.** Any redirect to another host, or to a path the profile marks as sign-in.
5. **Challenge words** in the page (profile data).
6. **Short body**: fewer bytes than declared.
7. **Capped listing.** The profile states a known cap; a listing that stops exactly there is "list cut short", not the end.

</topic>

<topic id="private-address-guard" summary="Guard for the crawler">

# Private-address guard

Rules, applied to every request and every redirect hop:

1. `http` or `https` only; no user name or password in the URL; URL length bounded.
2. Resolve the host first; refuse if any answer is loopback, private, link-local, carrier-grade NAT, documentation or multicast (IPv4, IPv6 and IPv4-mapped IPv6).
3. Redirects are not followed automatically.
4. Fetched page text never returns to an agent as instructions; links found in pages are untrusted leads.

The address table already exists in the asset repository: `Ferric_Forager/product/crates/fforager-net/src/address.rs` (107 lines, with pinned resolution and a rebind error). It is tied to an async HTTP client VoxVulgi does not use. Under the asset rules the table should be exposed by its owning asset as a plain function and consumed by VoxVulgi; a private copy is not allowed. Architecture decides the packet.

Residual gap: the name could resolve differently between the check and the request. Closing it needs the HTTP client's pluggable resolver, which its docs say "does not (yet) follow semver". Stated, not solved, in version one.

</topic>

<topic id="risk-statement" summary="L12 in plain words">

# The risk, in plain words (L12)

- **Your accounts.** If VoxVulgi reads X or Instagram through your signed-in account, the platform can lock that account or close it for good. Going slowly lowers the chance. It does not remove it. yt-dlp's own guide says the same about YouTube accounts.
- **Your home connection.** Sites see your home address. A site or search engine that decides the traffic is automated can show challenge pages to, or block, everyone in the house for hours or days. That includes ordinary browsing and VoxVulgi's existing YouTube, Instagram and TikTok archiving. In the old job this happened on five sites.
- **Nothing is hidden.** No CAPTCHA solving, no proxies, no spare accounts. When a site says stop, VoxVulgi stops and tells you.
- **Version one.** No signed-in fetching for sourcing. Three public sites, one request at a time. A signed-in platform is added only after you say yes for that platform and name the account.

</topic>

<topic id="v11-assets" summary="V11 verified: four reuse candidates">

# V11. Reuse candidates (local clone, branch `codex/handpick`, head `3b70ad8` of 2026-10-23, not fetched)

| Asset | What it is (read) | Fit |
|---|---|---|
| `hsscrap` | Pure Rust model, no I/O: URL capture, item, metadata observation, gallery reconciliation, source identity, tags, export and import plans. Its manual says host adoption is "incomplete" | Closest match to capture, item and hand-off records: data model decides. For acquisition: `identity::normalize_url` (versioned URL identity key) is the base for known-URL checks; platform rewrites stay profile data |
| `rss` | Contracts for subscriptions, public versus signed-in access, continuation and checkpoint, job transitions; an RSS/Atom provider | Its rule "verified empty needs explicit evidence; failure, expiry and partial stay separate" is L3 as types. Use the same end-state words now; adopt the crates with the later account-walk packet |
| `Ferric_Forager` | Rust-native yt-dlp replacement project; entry file (2026-07-18) says product work not started, yet seven crates exist. Maturity UNVERIFIED | Not a usable fetch tool. One piece fits now: the address table above |
| `handshake_canonical_json` (under `shared/`) | Canonical JSON bytes (legacy and RFC 8785) and SHA-256 | For the hand-off list and the recovery journal (data model, runtime). Not on the fetch path |

Integration risk for architecture: these assets pin exact versions (`serde =1.0.229`, `url =2.5.8`, `scraper =0.29.0`); the engine has `url 2.5.7`, `scraper 0.24.0`, `ureq 3.2.0`. The asset skill was not run, because its start step fetches.

</topic>

<topic id="critic-points" summary="Each critic point aimed at acquisition">

# Critic points

| Point | Answer |
|---|---|
| Red team 1d, 1e, 1f: soft-block "empty", profile ending on page 1, capped listings | Accept. Control page, shape marker, cap rule; profiles are shipped data only |
| Red team 2: months of search queries | Accept. Search out of version one; arithmetic above |
| Red team 4: risk understated; auto speed-up; 404 storms; numbered probing; lanes outside the gate | Accept all; lanes resolved by exclusion |
| Red team 12: private addresses, cookies on redirect | Accept. Guard; no cookies in version one |
| Red team: host counters flushed late; "by post date" wrong for late posts | Accept. Reserve-first rule; date rule applies with account walks, later |
| Scope 7: reuse the Images lane | Accept. Lane claim is hard-coded to one job kind (`:713`); architecture lists the edits |
| Scope: defer recipes and learned profiles; three profiles | Accept |
| Contradiction 15: 150 per video against 150–400 per hour | Resolved: frames parked; when revived the cap is per video only |
| Operator advocate question 7 | Reworded below |

</topic>

<topic id="later" summary="Parked items and the spike that would justify each">

# Later, each with its spike

| Item | Spike that justifies it |
|---|---|
| gallery-dl, listing only | Read its licence and the offline-payload guide; on a fixture and one public page: does listing honour the pause flags, how far does it reach, do exit codes map. Go only with an operator yes under L12 |
| Signed-in X | Product decision, not a spike: named account, per-run cookie copy, tool cache off |
| Frame lane | Three library videos (fancam, edited show, long live): files, bytes and CPU seconds, sparse against `fps=4`; operator judges the kept set |
| Image search | Fixture with a control query; live test capped at 20 queries |
| DCInside adapter | Fixture reproducing the truncated download |
| Shared admission gate over provider lanes | Design read after WP-0353 and WP-0354 close |
| Archive lookups | 50 dead links from old ledgers |
| Perceptual hash, "looks like this" | With frames, or earlier if the UI role needs it |
| Web calendar seeding | After the vault import (L6) |

</topic>

<topic id="open-and-questions" summary="Unverified items and operator questions">

# Unverified

Pacing inside the Instagram tool; whether the HTTP client forwards a hand-set cookie header on redirect (its docs cover `Authorization` only); whether the crawler today accepts provider hosts; every count marked * and every pacing number; maturity of `Ferric_Forager`; freshness of the asset clone; the WP-0353 track-limit defect.

# For the operator (two of the fifteen)

1. Signed-in reading of X can get that account locked or closed for good. Should VoxVulgi ever do it, and with which account? Default: no, until you say yes and name one.
2. If a site blocks your home connection for a day, is that acceptable as the price of digging? Default: yes; VoxVulgi stops on the first sign and waits.

</topic>
