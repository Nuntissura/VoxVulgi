---
file_id: sourcing-manager-planning-20261203-round-3-acquisition
file_kind: research_report
updated_at: 2026-12-03
role: acquisition_and_sources
round: 3
authority: none (planning input)
---

<topic id="decisions" summary="Final acquisition decisions">

# Decisions

1. **First three sources: Wikimedia Commons, asiachan, Newsen.** Fallback order: Xportsnews, StarNews, OSEN, then kpopping and Fandom (both refused; one more try each from the home connection in the spike, then parked).
2. **Press is read by VoxVulgi, not fed by agents.** Newsen and Xportsnews expose their own site search by name. VoxVulgi runs the subject's names (operator data) against it. This removes the round 2 contradiction. Depth of that search is a spike.
3. **One hand-in covers the long tail (M12).** An agent hands in pairs of (direct picture link, page it came from). VoxVulgi fetches them paced and records the provenance. The same entry serves the Commons file list and any site without a profile.
4. **Two fetch entries, one capture.** A lister outside the crawler reads listings (pages or JSON). The existing crawler captures: by page (exists) or by pair (small new entry). The crawler cannot walk by itself (verified below).
5. **Existing archiver refreshes count as measured walks (M1)** under four conditions (section "m1").
6. **Six crawler fixes are on for every Sourcebook run** with no switch an agent can reach. Each has a named proof (section "m11").
7. **One fixed set of request headers per source, never changed after a refusal.** A refusal is an answer; the source moves to the fallback list. Today's crawler sends a browser-style name; whether Sourcebook keeps it is the lead's call under the boundary.
8. **The clock can be the existing image-subscription scheduler** (60 s scan, due time, interval, stop and resume: `surreal_trial_workers.rs:770-777`, `image_subscriptions.rs`). Runtime decides; it already passes no cookie.
9. **Frames and X are outlined for Milestone 3**, each behind a spike or the operator's yes.

</topic>

<topic id="m12-reachability" summary="One public page request per candidate, results and choice">

# M12. What answered today

One request each, no sign-in, no retry. Made through the hosted page fetcher, so from a data-centre address, not the home connection. The home check stays a spike.

| Candidate | Result | What the page showed |
|---|---|---|
| Wikimedia Commons API (category file list) | Answered, JSON | Link, size, upload time, original date, author, licence; continuation token |
| asiachan (`kpop.asiachan.com`) | Answered | Tag page per person, paging `?p=n`, post pages by number |
| Newsen | Answered | Photo lists; name search in photo mode; article id starts with the date |
| Xportsnews | Answered | Photo category; site search by keyword |
| StarNews | Answered | Photo section; dated article paths; search page |
| OSEN | Answered | Photo section; no search address visible |
| Fandom API | **402 refused** | — |
| kpopping | **403 refused** (round 1 request; not repeated) | — |
| Reddit | Not measured: the fetch tool itself declines the host | — |

Not checked: each site's robots file and terms (one request was the limit). The spike reads the robots file before any walk; a disallow on the walked path parks the source.

**Why these three.** Commons is an official interface built for programs, with a true end of list: the safest proof of the loop. asiachan is a real gallery with a per-person page VoxVulgi can read to its end; the old job was slowed there at the old speeds, so it is the honest test of pacing. Newsen gives the press kind with a measured date in every article address. With M1, official accounts are a fourth source from day one, needing no new fetching.

**Arithmetic (pages × 2 s + pictures × 1 s; counts assumed).** Commons, 300 files: 5 minutes. asiachan, 3,000 posts with one post page each: 2.5 hours of fetching over 2 days (daily page limit). Newsen, 13,680 articles: 7 days at the daily limit.

</topic>

<topic id="hand-in" summary="The long-tail path">

# The hand-in (M12)

- Input: up to 50 pairs per task of (picture link, page link). The page link is required.
- VoxVulgi checks every link with the address guard, refuses YouTube, Instagram and TikTok hosts ("add it as a subscription instead"), and fetches at one picture a second, no cookie, no retry.
- **Page check, one request per page:** VoxVulgi fetches the page and looks for the picture link in it. Found: provenance is measured. Not found, or the page refuses: the picture is kept with "page claimed by agent".
- Start limit for a host without a profile: 500 pictures a day.
- Anything other than a complete picture is recorded as "out of reach", never as an error to retry, and never holds an event's colour.
- Agents may look at sites; they never download in bulk. Their own reading is outside VoxVulgi's limits, which the manual says plainly.
- **"Mentioned but not listed" (M8)** comes free from pages VoxVulgi fetched: hosts linked, account addresses in known shapes, and credit marks with a handle, minus the source list. Old ledger hosts are added once. No extra requests.

</topic>

<topic id="crawler-verified" summary="What the existing crawler can and cannot do">

# What the crawler can do (read in source)

| Question | Answer | Where |
|---|---|---|
| Ordered walk of a listing | No. Links are collected in unordered sets | `image_batch.rs:1505-1506, 513-528` |
| Stop at a known item | No. Known pictures are skipped; the crawl continues | `:1584-1588` |
| Resume from a cursor | No. Visited pages live in memory | `:324` |
| Say why it ended | No. The summary has counts only | `:145-159` |
| Read a JSON listing | No. A page must be HTML | `:394-398` |
| Take a direct picture link | No, for the same reason | `:394-398` |
| Refuse provider hosts | No. Any http or https host passes | `surreal_trial_images.rs:334-340` |
| Agent image command | Runs with no pause, 4 pages | `surreal_trial_workers.rs:445-454` |

Restart of a job left running after a crash, and priority between the operator's image jobs and Sourcebook's: NOT_INSPECTED (runtime).

**Engine files that need a hook for acquisition (M6):** `image_batch.rs` (six fixes, pair entry, end reason), `surreal_trial_images.rs` (page link stored, as the scope critic found), and the scheduler files only if runtime reuses image subscriptions. The lister, pacing, guard and block rules live in the new gates crate.

</topic>

<topic id="m11" summary="Crawler fixes and their proofs">

# M11. Fixes and proofs (local fixture server, no real site)

| Fix | Proof that passes |
|---|---|
| Pause before every request | A page with 20 pictures in 3 sizes: fixture log shows no two requests to one host closer than 70% of the set interval |
| Stop on refusal | Third page answers 429 with a wait of 120 s: zero requests in the next 120 s; job ends "rate limited"; a wait row carries the wake time. Same for 403 and 503 |
| No automatic redirects | Page redirects to a second fixture host: that host logs nothing; result "redirect refused" |
| No cookie | Fixture logs no cookie header on any page or picture request |
| Address guard | Links to loopback, private, link-local and the cloud metadata address, direct and by redirect: no connection opens; result "address refused" |
| Whole picture | A file cut at 30% with full length declared, and one with the right length but no end marker: neither is stored, no library item |
| Blocked is not empty | Control page turns into a challenge page mid-run: result "blocked" |
| Provider hosts | A YouTube, Instagram or TikTok link is refused with the pointer to subscriptions |

Separate note for the lead: the operator's own image jobs still send a typed-in cookie to every host. That is an existing fault outside Sourcebook; it deserves its own small fix.

</topic>

<topic id="m1" summary="What a finished refresh proves per provider lane">

# M1. What a finished refresh proves

Verified: a refresh lists the subscribed address and records per item the address, title, publish date, state (discovered, queued, held, failed) and library item, plus a total for the subscription (`surreal_trial_provider_index.surql:80-114`). YouTube and TikTok list everything unless an item limit is set (`playlist_index.rs:92-112`). Instagram has an item limit of 0 to 500 and switches for posts, reels and stories (`instagram_subscriptions.rs:25-28, 131`).

| Lane | Proves | Does not prove |
|---|---|---|
| YouTube | The listing was read to its end at that time; N items with dates | Items that errored: the listing runs with errors ignored, so skipped items are invisible. Other tabs of the channel. Deleted or private items |
| Instagram | Posts, reels, stories per the switches, up to the limit | Highlights, tagged posts; stories without a session; whether limit 0 means "all" (NOT_INSPECTED) |
| TikTok | The listing was read; any error fails the refresh, a clean signal | Deleted or private items |

**A refresh counts as a measured walk when:** it succeeded; no item limit was set (otherwise "newest N only"); the total did not shrink since the last success; and for an event, every listed item published in the event's window has a library item. Items still queued, held or failed keep that source at Partly, with the count shown.

The publish date is when the platform posted it, not the day of the event, so placement says "placed by date". Items without a date wait under "No event yet". No refresh shows that an item is about the subject.

</topic>

<topic id="frames-outline" summary="Milestone 3 frame lane outline">

# Frame lane outline (Milestone 3, CPU only)

Input: a video already in the library and in a book (M1). No download.

1. **Spike** (below).
2. **Moments.** ffmpeg decodes key pictures only, at 360 px, into memory; VoxVulgi keeps the time of each picture that differs from the last kept one and is sharp for that video. One row per video holds the list. The video in the book shows a strip of moments. No files written.
3. **Keep.** The operator picks moments, or takes the top 150 (300 for a short single-person video). Only those are written at full size, as pictures whose origin is (video, time).
4. **More around this moment** (±5 s).

One ffmpeg at a time, two threads, low priority, hardware decoding explicitly off. Identity stays with Facial.

</topic>

<topic id="x-outline" summary="What reading X would need if the operator says yes">

# X, if the operator says yes

1. A yes that names the account, after the risk statement: the account can be locked or closed for good.
2. X added to the sign-in window as a fourth provider (three are fixed today).
3. A lister: gallery-dl in listing-only mode, behind spike A9. No hand-written client; the old job's broke.
4. X becomes a provider lane like the other three: one job at a time, its own wait row per account; a finished account listing counts as a walk under the M1 rule. This edits lane code, so it follows the open packets.
5. Start pace: 3 to 5 s between listing requests, a daily page limit per account, the tool told to stop rather than wait. Pictures come from the public file host at one a second, without the cookie.
6. Any sign-in prompt, lock notice or refused session pauses the provider until the operator looks. No second account, no retry of sign-in.
7. Proof needs the operator present: one account, five listing pages.

</topic>

<topic id="critic-points" summary="Round 2 critic points aimed at acquisition">

# Critic points

| Point | Answer |
|---|---|
| Red team 1: little to walk; press not walked | Changed: three sources that answered, press by site search, official accounts through M1 |
| Red team 3, 4: source list completeness; tests reach agent-chosen hosts | Accept. "Mentioned but not listed"; a test is the control page plus one listing page, guard applied, 10 new hosts a day |
| Red team 10: fixes opt-in and thinly proven; resolution gap | Accept. Always on, one proof each, gap is spike A5 |
| Scope S6, S9, JSON source | Answered above |
| Round 3 item 11: shared assets | The address table is needed by the first-source packet; no private copy; architecture schedules the asset change |

</topic>

<topic id="spikes" summary="Spikes owned by acquisition, with pass values">

# Spikes

| # | Measured | Passes when |
|---|---|---|
| A1 | From home, after the risk statement: robots file plus control page per first source | Path allowed; control page answers with its marker and at least 5 pictures. Fewer than two sources pass: Milestone 2 runs on archiver sources, hand-ins and the fixture only |
| A2 | Listing depth: three listing pages per source, and one small list to its end | A next-page link or token on every page; a recognisable end; every item has an id |
| A3 | Pace: 200 pages and 300 pictures on one source at start values | No refusal, no challenge, control page still answers. Else the interval doubles and one repeat next day; second failure parks the source |
| A4 | The eight fixture proofs of M11 | All eight |
| A5 | Guard: a name that alternates between a public and a private answer, 100 tries | No connection to the private address. Else the gap stays stated in the manual |
| A6 | Refresh as walk: three subscriptions on a profile copy | Total equals item rows when no limit; at least 95% of items have a date |
| A7 | Hand-in: 50 pairs over 5 fixture hosts | Every stored picture has page link, seat and the page-check result; refused hosts read "out of reach" |
| A8 | Frames (Milestone 3): one-take clip, edited show, long live | Analysis at most 120 CPU seconds per video hour; nothing written during analysis; at most 300 kept and 150 MB per video hour; operator finds 8 of 10 chosen moments within 2 s; graphics card idle |
| A9 | gallery-dl listing (only after a yes on X): fixture | Request gaps at least the set pause; exits on 429 instead of waiting; writes no media |

</topic>

<topic id="appendix-text" summary="Final appendix text, under 400 words">

# Appendix D. Acquisition (final text)

- **Sources in version one.** Official accounts VoxVulgi already archives (YouTube, Instagram, TikTok) are linked to a subject; their own lanes keep fetching with their own pacing and sign-in. Three public sources are read by VoxVulgi: Wikimedia Commons, asiachan, Newsen. Fallbacks in order: Xportsnews, StarNews, OSEN. kpopping and Fandom refused an automated request on 2026-12-03 and are parked.
- **Any other site.** An agent hands in pairs of picture link and page link; VoxVulgi fetches them slowly, checks the page once, and records where each picture came from. Up to 50 pairs per task.
- **Pace.** One request at a time. A page every 2 s, a picture every second. Per site per day: 2,000 pages, 5,000 pictures; 500 pictures for a site without a profile. No automatic speed-up.
- **Stopping.** A refusal, a challenge page, a redirect to another host, a short file or a failed control page stops the run and sets a wait of one hour, doubling to a day. The site's own wait time wins. Blocked is never shown as empty.
- **Safety, always on for Sourcebook:** pause before every request; no automatic redirects; no cookie; no private or local addresses; whole-file check; YouTube, Instagram and TikTok hosts refused. One fixed set of request headers per site, never changed after a refusal.
- **A walk ends five ways:** true end, reached known, capped, blocked, empty and unconfirmed. Only the first two count.
- **An archiver refresh counts as a walk** when it succeeded, had no item limit, its total did not shrink, and every item in the event's window was downloaded. YouTube listings ignore items that error, so the count can be short.
- **The existing crawler cannot walk by itself** (no order, no cursor, no end reason, HTML only). A small lister reads listings; the crawler captures.
- **Not in version one:** signing in for sourcing, X, search engines, community boards, video frames, archive lookups, near-duplicate detection.
- **Unverified:** every pace and limit; listing depth of each source; robots files; the home-connection result; whether Instagram's limit 0 means "all".

</topic>

