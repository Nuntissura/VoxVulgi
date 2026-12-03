---
file_id: sourcing-manager-planning-20261203-round3-workflow
file_kind: research_report
updated_at: 2026-12-03
role: workflow_expert
round: 3
---

<topic id="decisions">

# Workflow report, round 3 (final)

## Decisions

**D1. Colour rule (M2).** The colour is computed over sources, not kinds. Each source of a subject is in one of three groups, set by VoxVulgi, never typed:

- **Reachable**: VoxVulgi can read it today. Either a public site with a shipped profile, or an existing YouTube, Instagram or TikTok subscription linked to the subject (M1).
- **Out of reach**: known, but no way to read it in version one (fan accounts on X, Weibo, boards).
- **Proposed**: suggested, not yet accepted (D4). Counts for nothing.

| Event shows | Exactly when |
|---|---|
| Grey, "Not started" | No reachable source, or none has finished a read yet |
| Amber, "Partly" | Some reachable source has not been read back past the event's date (unfinished, cut off by the site, or the subscription was archived only from a later date), or a fetchable link on the event is unfetched |
| Green, "Dug · N sources" | N is at least 1; every reachable source was read back past the event's date with a clean end; no fetchable link left |
| "Waiting", with a sentence | A reachable source for this event needs the operator. A site that refused and has a retry time stays amber with "next try 14:20" |

Beside the colour, never changing it: **"Out of reach: 21"** and **"Mentioned, not listed: 12"** (D5). Links on refused hosts park as out of reach.

- An event with no source at all is grey: "no source known yet". Listing nothing can never give green.
- Kinds of source appear only in Details. This removes "weakest kind" and the undefined empty kind.
- **Dig deeper** is offered only when a reachable source is unfinished for that event or a link is fetchable. Otherwise: "Nothing more possible until reading X is allowed".
- A linked subscription covers its oldest archived item up to its last successful refresh. Earlier events are amber: "archived from 2024-03 onward".

**First subject, realistic picture** (job 0007's idol; illustrative until spike W3): "out of reach: 21" on every row. With two reachable sources (say the group's official channel, already archived, and one public site), recent events can show "Dug · 2 sources · out of reach: 21"; older events are amber; most adopted pictures sit under "No event yet". The sketch should say "looked through 2 sources, 38 new pictures", not 14 and 212. If W3 finds no subscription and no site answers, every event is grey and Part 1 says so.

**D2. The clock exists already (M3). Verified in source.** The Images lane loop scans every 60 seconds (`surreal_trial_workers.rs:28`, `:770-777`) and queues one image job for each recurring image source that is due (`surreal_trial_images.rs:184-200`, `:306-311`). A source row already carries its interval (default 360 minutes, limits 5 minutes to 7 days, `image_subscriptions.rs:112`), page limit, delay, next allowed time, stop flag and "needs attention" reason (`image_subscriptions.rs:17-52`). The provider lanes have the same 60-second scan (`surreal_trial_workers.rs:754-762`).

- A public source VoxVulgi reads is **one existing recurring image source row** plus one Sourcebook side row. No new timer, thread or lane.
- Weekly re-read = the row's interval at its maximum, 7 days. Catching up = the 5-minute interval until the read reaches its end. One slice is one job; the existing "no second job while one is queued or running" rule serialises slices.
- "Next try 14:20" = the row's existing next-allowed time. Pause = the existing pause flags. If automatic checking is switched off in Options, the screen says so and nothing runs.
- **Honest hook:** one added call in that 60-second block that turns finished jobs and finished provider refreshes into end states and colours. That edits the worker file. "No new timer" holds; "edits only the crawler file" does not.
- These rows also show in the Image Archive source list, labelled Sourcebook.

**D3. Thin-library rule (M4).** Packet 0 measures two numbers (spike W1). **Normal order** if the library holds at least 1,000 pictures and at least half of a 200-picture random sample is 1,080 px or more on the short side: gallery → tags and notes → subjects → calendar → recovery → adoption. **Thin order** otherwise: gallery → tags and notes → recovery → adoption (files and old facts only) → subjects → calendar; the adopted batch gets its subject with one click when subjects arrive and is placed by date when the calendar arrives. The recovery drill precedes the first hash name in both orders. Told to the operator, not asked.

**D4. Adding work is not free (M8).**

- Everything an agent adds starts **proposed**: sources, names, events, a link between a subscription and a subject. Proposals change no colour and no count. One list per subject, with accept all, reject all, reject by agent.
- A proposed source on a site with a shipped profile is **test-read** by VoxVulgi, at most 15 requests. It becomes listed only if an operator-approved name of the subject appears on at least 3 of the first 12 items. Otherwise it stays proposed, reason shown.
- A site VoxVulgi has never fetched needs one operator tick before any request. Handed-in picture links (M12) are fetched only on listed or ticked sites; others park.
- Start numbers (with runtime and agent tooling): 10 sources and 50 links per task; per agent per day 30 sources, 300 links, 20 events; 50 open proposals per subject, then "list full"; 10 test reads per subject per day.
- The "right person?" task gives an opinion that only raises attention and hides nothing. Version one has no identity check; other members' pictures arrive as found.

**D5. "Mentioned, not listed" is in version one, in its cheap form.** (a) At adoption, from the old job's own lists: accounts and sites named there that are not on the source list. (b) During reads: outbound sites and @names on pages VoxVulgi fetched, counted once per page, shown at 3 pages or more, minus a stop-list. It feeds find-sources tasks. If the crawler cannot hand over page text (acquisition's spike), ship (a) only.

**D6. Thoroughness has no search steps.** Quick: weekly, new items only. Normal: once to the true end, then weekly. Everything: Normal plus a monthly full re-read (a due date on the side row). My round 2 weekly searches and the "press back catalogue" row are withdrawn; press pictures arrive when an agent hands in the article link.

**D7. Adoption joins by date only. Verified.** The 92 old rows with an event ID carry 18 distinct IDs: one is in the 43-row event index, none in the 456-row list. The IDs contain a date, so date matching loses nothing. Three named folders are listed one level deep (accepted, operator rejects, small images), not two.

**D8. The 456 candidates.** Bulk confirm is offered only for the 182 rows labelled from an authority list, or rows holding a placed picture. The 90 unlabelled clusters stay folded until pictures arrive.

**D9. The other 1.48 million old files** are closed as "not counted, never registered"; no packet needs the answer (optional check W6).

</topic>

<topic id="operators-week">

## The operator's week, with M1 in place

- **Once per subject:** tick which existing subscriptions are hers. New downloads then enter her book by themselves and land on the calendar by upload date, marked "placed by date".
- **Daily, two minutes:** a Windows notification comes only when something waits for you. Otherwise open "While you were away": new pictures and videos per event; hide junk; drag a wrongly placed one.
- **Weekly, twenty minutes:** calendar first. Confirm "posted within two days of this event: add these 12?"; add announced appearances (one line, or paste a link or screenshot as an attachment); clear the proposals; read the trust line; press Dig deeper where offered.

**What you do with agents now** (for Part 1): "You no longer tell agents to scrape. Start an agent and say: do the Sourcebook tasks. It answers VoxVulgi's questions (where else is she posted, which event is this) and hands in picture links it finds; VoxVulgi does the fetching. With no agent running, VoxVulgi keeps reading the sources it knows and the questions wait."

</topic>

<topic id="old-jobs-and-frames">

## Remaining old jobs and frames (M13, item 4)

1. **Job 0006 accepted stills.** Same list format as 0007, same procedure. One more subject.
2. **Jobs 0005, then 0004 accepted stills.** Table-file lists and a reject list: one small extra reader (shapes from the data model role). Two more subjects.
3. **Accepted frames of 0007 (174,084) and 0006**, last. Trigger: the Media Library switch is done (frames hidden by default, own count) and the frame lane exists, so old and new frames are one kind of item. The videos were deleted; these frames cannot be re-made.
4. Raw frames: never.

Each job: dry-run report, operator approval, registration. No old claim carries over.

</topic>

<topic id="critic-points">

## Critic points aimed at workflow

| Point | Answer |
|---|---|
| Red team 1 (nothing to read; sketch shows unreachable states) | Accepted: M1 supplies material; sketch per D1; press is hand-in only |
| Red team 2, scope 5, advocate (amber carries nothing; Dig deeper useless) | D1 |
| Red team 3 (short source list undetectable); 4 (free additions) | D5; D4 |
| Red team 5, scope 3 (no clock) | D2, verified |
| Red team (my thoroughness steps against decision 8) | D6 |
| Advocate (landing screen one packet late) | Its three sentences and waiting lines ship with the first source packet; trust line and "next seven days" stay |
| Scope 4, 7, 8; bulk confirm premature | D1; D7; D7; D8 |
| Silent limits | Part 1 says: most adopted pictures start under "No event yet"; no identity check; reading continues only while VoxVulgi is open and automatic checking is on |

</topic>

<topic id="operator-questions">

## Final questions for the operator (10)

| # | Question | Default | What changes |
|---|---|---|---|
| 1 | Who is the first subject? | The idol of the newest old job | The sketches, the first sources, which old pictures come in |
| 2 | Which name: Sourcebook, Chronicle, Sourcing Desk? | Sourcebook | The label everywhere; costly to change later |
| 3 | Why meaningless file names: so nobody looking at the disk can tell, or just neutral and tidy? | Neutral and tidy | If privacy: safety copy kept elsewhere, readable copies discouraged |
| 4 | If a site blocks your home internet connection for a day, other browsing included, is that an acceptable price? | Yes; VoxVulgi stops at the first sign | If no: fewer sites, slower |
| 5 | After version one, should reading X fan accounts through an account of yours be built? That account can be locked for good. | Ask me again once I have used version one | Until then fan accounts stay "out of reach" |
| 6 | How many subjects in the first months: one, a handful, dozens? | A handful | Subject list design |
| 7 | How do you hear about upcoming appearances (X, Weverse, fan calendars, screenshots)? | X and official notices | Which add path comes first |
| 8 | After version one, bring in the accepted pictures of the three older jobs (three more subjects)? | Yes, newest job first | Three more books early |
| 9 | The old jobs' 174,000 accepted video frames: bring them in later, hidden unless you ask for frames? | Yes, later | Otherwise they stay in the old folders |
| 10 | Start beside the VoxVulgi work still open, or after it? | Beside it | Start date |

Dropped from the advocate's ten: old pictures before or after the calendar (D3 decides by measurement); other members at group events (cannot be carried out without an identity check); the notification (M15: on).

**Told, not asked:** the measured library count and the order it gives; Normal thoroughness; a new site needs one tick; proposals never change a colour; automatic checking must be on; the notes vault is read, never written; the picture store is on the data disk.

</topic>

<topic id="appendix-text">

## Appendix B. Workflow (final text)

- **Sources** are reachable, out of reach or proposed; VoxVulgi sets the group. Reachable means a public site with a shipped profile or an existing subscription linked to the subject.
- **Colour** per event, over reachable sources only: grey (none read), amber (not all read back past the event's date, or a fetchable link remains), green "Dug · N sources" (N at least 1, all read past the date with a clean end), Waiting (needs the operator). Two separate counts never change the colour: "Out of reach" and "Mentioned, not listed".
- **A read ends** five ways, all measured: true end, reached known, cut off, blocked, empty and unconfirmed. Only the first two count. Blocked is never "nothing found".
- **Clock:** the existing 60-second scan of the Images lane and the provider lanes. A read source is a recurring image source row; weekly re-read is its interval; catching up uses the 5-minute interval; waiting uses its next-allowed time. One added call settles finished reads.
- **Claims:** everything an agent adds is proposed and changes nothing until VoxVulgi's test read or the operator accepts it. Lowering work always needs the operator.
- **Thoroughness:** Quick, Normal, Everything; no search.
- **Order:** normal or thin, chosen by the measured library count (1,000 pictures, half of a sample at 1,080 px).
- **Calendar:** the vault is read, never written; its eleven statuses show as five words; a passed date proves nothing; subscription items are placed by upload date and marked so.
- **Adoption:** from the old job's lists only; three named folders listed; joined by date; nothing starts Dug.
- **Hand-off:** one neutral list keyed by file fingerprint; version one makes the folder only.
- **While you were away:** three sentences, up to five waiting lines, new pictures per event, next seven days, trust line.

</topic>

<topic id="spikes">

## Spikes owned by workflow

| # | Measured | Passes when | If it fails |
|---|---|---|---|
| W1 | Picture count in the live library; short side of a 200-picture random sample (packet 0, one read) | 1,000 or more, and half the sample at 1,080 px or more | Thin order (D3) |
| W2 (with runtime) | Fixture source of three slices on an isolated hidden profile, no bridge call after the start | Three jobs queued by the existing scan and the end state recorded within three slice times plus 18 minutes; no new timer in the diff | Runtime designs the smallest new tick |
| W3 | Existing subscriptions belonging to the first subject, with item counts (one read) | At least one with 50 items | Part 1 says "subscribe to her official channels first"; sketch shows grey |
| W4 | "Mentioned, not listed": 10 fixture pages with 5 planted names; old-job half timed on job 0007's lists | 5 of 5 found, at most 2 junk entries; old-job half under 60 s, no folder listed | Ship the old-job half only |
| W5 | Share of a linked subscription's items whose upload date falls on exactly one event (same day to two days after) | 30% or more | Placement by date offered per item, not in bulk |
| W6, optional | One count per top-level folder of job 0007, with the operator's yes | 95% in review and scratch folders | Report before any tree is deleted |

NOT_INSPECTED: the live library and subscription counts (W1, W3); whether the crawler can stop at a known item or resume (acquisition's spike). If it cannot, D2 still queues the jobs; only the content of a slice changes.

</topic>
