---
file_id: wp-0370-sourcebook-sites-hand-in-refinement
file_kind: refinement
updated_at: 2026-12-27
status: draft_ahead
---

<topic id="summer-first">

<a id="summer-first"></a>

## 2026-12-27 decision

WP-0369 is cancelled. Retain the event hand-in path and verify weekly counts on the Handed in shelf. No New tab dependency.

## 2026-12-26 amendment

Use WP-0373 link capture for hand-in and WP-0374 for original URL rules. Choose the two additional sites using observed Korean and overseas coverage gaps within the existing candidate and approval rules.

Current scope takes precedence over earlier scheduling and duplicated tool ownership. VV-0373-POLICY-007 retires robots work throughout older drafts. Keep all other proof and consent gates.

**Failure check**  Hand in a known URL and a new original. Verify duplicate reuse, provenance and the existing per-site limits.

</topic>

<topic id="scope" wp="WP-0370" status="draft_ahead" summary="What the packet does and why">

# Scope

Packet 14 of Sourcebook (plan delivery row 14: "Two more sites; hand-in via 'I found one you missed' | No fetch at an unticked site; image servers refused | 13"). Contract: `WP-0370_SOURCEBOOK_SITES_HAND_IN_v1.json`. Written ahead on 2026-12-12 at 9687f5c on the operator's request; reviewed independently twice (review-1 and its recheck, review-2) but not lead-confirmed.

For a reader with no context:

- Packet 12 made VoxVulgi read one public site by itself. This packet adds **two more sites** (default asiachan and Newsen, chosen from packet 12's spike 11 record and the fallback order Xportsnews, StarNews, OSEN), each added only with the operator's yes.
- It also lets the operator hand in a single picture VoxVulgi missed: **"I found one you missed"** takes a picture link and the page it is on. Before VoxVulgi sends anything to a site it has never fetched from, the operator ticks that site. After the tick, at most 200 handed-in pictures a site a day. The page is read once to see whether the picture is really on it ("seen") or not ("claimed").
- Image servers of YouTube, Instagram and TikTok are refused with "add the account as a subscription"; X and Weibo with "out of reach in this version". Nothing is requested for a refused link.
- Handed-in pictures land in the chosen book and on a **Handed in** shelf.

</topic>

<topic id="current-state" wp="WP-0370" summary="Code facts read at 9687f5c (re-verify at start)">

# Current state at 9687f5c

- Refused domains: `voxvulgi_gates/src/rules.rs` `SUBSCRIPTION_DOMAINS` with `SUBSCRIPTION_POINTER` (15 domains: youtube, youtu.be, ytimg, googlevideo, ggpht, instagram, cdninstagram, fbcdn, tiktok and six TikTok/Byte CDNs) and `OUT_OF_REACH_DOMAINS` with `OUT_OF_REACH_POINTER` (x.com, twitter.com, twimg.com, weibo.com, weibo.cn, sinaimg.cn); `refused_domain()` matches exact or subdomain; sentence "Sourcebook does not fetch {host}: {pointer}.".
- No tick store (packet 12 creates the per-site consent record this packet reuses); `sb_host` holds pacing only (page 2 s, picture 1 s, caps 2,000 and 5,000 a day, wait 1 h doubling to 1 day). No hand-in cap.
- No single-link fetch: only `sourcebook.fetch.start` (crawl from a page, headless only). Packet 12 adds the link-pair entry.
- Tables: `sb_fetched` (WP-0367); `sb_image_source`; no `sb_link` (spec moved it to packet 15: VV-0365-TD-032).
- Shelves to reuse: `NoEventYetShelf.tsx` (445 lines), `UnplacedShelf.tsx` (422).
- Fixture origins limited to four (VV-0367-POLICY-020).

</topic>

<topic id="research" wp="WP-0370" summary="Research basis">

# Research basis (checked 2026-12-12, third-party sources only for the sites)

- asiachan: board pages titled "<Artist> Image #N – Asiachan KPOP Image Board" (Pinterest pins, wallpaper mirrors); described as a Zerochan sister site (Zerochan's footer links it; a secondary, AI-generated source claims shared hosting). Zerochan's API page (zerochan.net/api): `?json`, `p`, `l` up to 250, `&strict`, a username in the User-Agent, 60 requests a minute, anonymous clients may be banned. No gallery-dl extractor for asiachan. Its own API and robots: UNVERIFIED (not requested).
- Newsen: `news_view.php?uid=<14 digits + 4>`, photo series "[포토엔HD]", redistribution notice; listings and robots UNVERIFIED. Xportsnews, StarNews, OSEN URL shapes as in the contract; no public API found.
- Hand-in practice: link plus source page, one page check (plan Appendix D; round_3/acquisition.md :56-62; spike A4 at agent_tooling.md :231: if the link is found on its page under 70% of the time, origin is always "claimed").
- Refusal by registrable domain (critique_red_team.md :77-84).

Selected: profiles through packet 12's lister owner; operator tick per registrable domain; checks in a fixed order that makes zero requests for refused or unticked links; one page read per hand-in.

Rejected: requesting any of these sites while writing this draft; a free first 50 (plan F12 loser); 500 a day (superseded by Appendix E's 200 per site).

</topic>

<topic id="scope-edges" wp="WP-0370" summary="Scope edges">

# Scope edges

In: two site profiles; operator hand-in; tick; cap; page check; sb_link; shelf; status slot `handed_in`.

Out: agent hand-ins, `suggest`, tasks, proposed sources (packet 15); X and Weibo; sign-in; search engines.

</topic>

<topic id="red-team" wp="WP-0370" summary="Red team">

# Red team

| Risk or failure | Minimum control |
|---|---|
| A pasted link makes VoxVulgi contact a site the operator never agreed to | tick before any request, page check included; fixture log shows zero requests (A04) |
| A provider image server is fetched, bypassing its subscription lane | refused by registrable domain before any request (A05) |
| Look-alike domains slip past the refusal list | registrable-domain matching with look-alike tests (A05) |
| Hand-ins hammer a site | 200 a site a day; host gate pace and waits apply (A06) |
| A page claims a picture it does not show | origin 'claimed' recorded, never 'seen' (A07) |
| A site wants a username in the client name | operator decides; default skip (open decision 1) |
| Chosen sites hold nothing of the subject | sites chosen from spike 11 counts (decision 5) |
| sb_link created in two packets with different shapes | created here, extended by packet 15 (open decision 2); mentions get their own table in packet 15 |
| A tick and a site's consent disagree | one consent record per registrable domain, shared with packet 12 (A22) |
| A new site is walked live without a canary | per-site canary before the operator enables walks (A23); a tick enables live hand-ins only |
| An agent ticks a domain through ui_action | tick and hand-in controls have no agent id on installed profiles (A20) |

</topic>

<topic id="spec-plan" wp="WP-0370" summary="Spec rules to write at start">

# Spec plan

VV-0370-POLICY: the two sites and their yes; hand-in entry, checks in order, sentences; tick; daily cap; page check origins; Handed in shelf; seats never hand in or tick in this packet. VV-0370-TD: site profiles; `sb_link` and tick storage; check order in gates; counters; journal and restore kinds; amendment of VV-0365-TD-032/-047.

</topic>

<topic id="microtask-plan" wp="WP-0370" summary="Microtasks, order and gates">

# Microtask plan

| MT | Owns | Starts |
|---|---|---|
| MT-01 | two site profiles in packet 12's lister owner | after lead-confirm and the site choice |
| MT-02 | hand-in backend: sb_link, ticks in the consent record, cap, page check, capture, shelf read, error codes, journal and restore, book and placement calls | after lead-confirm |
| MT-03 | paste flow, tick dialog, Handed in shelf, New-tab line, manual | MT-02 command stubs |
| MT-04 | spec S0, four fixture origins, build, hidden proofs, live hand-in on the operator's go | S0 with lead-confirm; S1 after MT-01 to MT-03 |

</topic>

<topic id="review-1" wp="WP-0370" summary="Independent review 1 and how it was applied">

# Review 1 (2026-12-12)

WP-0370 FAIL (1 blocker, 5 major, minors). Applied as `D-2026-12-12-wp0370-review-1`: tick and operator hand-in window-only on installed profiles; ticks stored in packet 12's consent record; registrable-domain source as open decision 6 with osen.co.kr tests; refusals mapped to kernel codes and vv names (new TooMany code); spike A4's 70% rule as open decision 7; Referer as open decision 8; owners for book and placement calls; constant names corrected; the New-tab line 'Pictures you found that we missed'.

</topic>

<topic id="review-2" wp="WP-0370" summary="Recheck of review 1 and how it was applied">

# Review 2 (recheck, 2026-12-12)

Recheck FAIL (3 major, minors), applied as `D-2026-12-12-wp0370-review-2`: tick and hand-in controls without agent ids on installed profiles; one consent record per registrable domain shared with packet 12; a window tick enables live hand-ins for its domain (amends the VV-0368 live rule) while new site profiles need their own canary (A23); NOT_TICKED replaced by NotPermitted; vv names proven in packet 15; MT-01 and MT-02 files disjoint; New-tab line A24; proofs P19-P23.

</topic>
