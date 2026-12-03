---
file_id: sourcing-manager-planning-20261203-round-3-critique-operator-advocate
file_kind: critique
updated_at: 2026-12-03
round: 3
reviews: round_3/SYNTHESIS.md (draft_v3)
authority: none (planning input)
---

<topic id="scorecard" summary="Round 2 advocate points scored against draft v3">

# Scorecard of the round 2 advocate's points

| # | Round 2 point | v3 | Note |
|---|---|---|---|
| 1 | Say how many pictures the library holds; choose the order from that | Partly | Rule M4 and spike 1 exist; the number is still unmeasured. Part 1 says so honestly. Nothing more possible before packet 0 |
| 2 | Add to book, archive-to-subject link, placement by date in Milestone 1 | Done | Steps 3 to 5, packets 4 and 5 |
| 3 | Amber must say something; hide Dig deeper where nothing more is possible | Partly | Fixed for fan accounts. Decision 4 makes every event older than her archives amber with no button: the amber wall returns for most of her history (see `first-week`) |
| 4 | What the operator does with agents now | Partly | The sentence is there, but "now" is wrong: agent tasks ship in packet 12, the last one |
| 5 | Realistic numbers; name the refusing site | Done | "2 sources, 38 new"; "two sites already refused a test request" |
| 6 | Calendar opens first; pictures on rows; agents propose upcoming events | Partly | Pictures on rows: done. Opening tab is decided in `ui_frontend.md` decision 1 but missing from the synthesis; the mock shows Gallery selected. Agents proposing upcoming events exists (`event` row) but Part 1 does not say it |
| 7 | Landing screen ships with the dig loop | Not done | New tab is packet 10, digging is packet 9, despite `workflow.md` agreeing to ship its three sentences with the first source packet |
| 8 | Ten questions | Done | |
| 9 | One word for the safety copy; no "home address", "challenge pages", "walked", "ledgers" | Done | In Part 1. "Journal" survives only in Part 2 |
| 10 | Real pictures before the operator reads | Not done | Still text sketches; clickable mock-ups come in packet 0. Acceptable if the first screen holds only two sketches |
| Bring-back 1 | Small pictures on calendar rows | Done | |
| Bring-back 2 | Windows notification, only for "waiting" | Done | On by default, never raises the window |
| Bring-back 3 | Paste a link or screenshot onto an event | Done | As an attachment; agent may read it in packet 12 |
| Remark | "For videos nothing changes yet"; Media Library switch first after version one | Done | Videos now play in the new gallery too |
| Remark | Part 1 mentions the help page on every screen | Not done | Only in the quality-of-life list |

</topic>

<topic id="part-1-aloud" summary="Part 1 read as the operator: words to replace, length, appeal, timing">

# Part 1 read aloud as the operator

**Length.** About 1,180 words: about 875 of text plus a 305-word sketch block with four screens. Over budget once the sketches count, and the ten questions sit about 400 lines further down.

**Appeal.** The gallery and calendar steps sell it. Then "will not do", "costs" and "risk" take about 40% of the text. The honesty is right; the bulk is not. Each needs at most five short lines.

**Timing.** It says the order but not "how much later", and not when they are asked to do something. Delivery has 13 packets and two operator gates, G1 ("you have used Milestone 1") and G4 ("confirm the next part"). Part 1 should group the steps:

- **First part, steps 1 to 5** (packets 1 to 5): gallery, then tags and notes, then her book, then the calendar. *Then we stop and you try it.* Steps 1 and 2 are small; step 3 is the biggest of the five.
- **Second part, steps 6 to 7** (packets 6 and 7): safety copy, old pictures.
- **Third part, steps 8 to 10** (packets 8 to 12): digging, the New screen, agents. Digging (packet 9) is the single biggest step of the plan. *Then you say what comes next.*

**Words and sentences to replace:**

| v3 text | Problem | Plain replacement |
|---|---|---|
| "A safety fix: agents can no longer move your screen" (step 2) | Not something they see; reads like a bug they did not know about | Remove from the list. One line under it: "Also fixed early: agents can no longer switch VoxVulgi's page while you use it." |
| "archives you already keep", "linked archives" | They know these as their YouTube/Instagram/TikTok subscriptions in VoxVulgi | "the YouTube, Instagram and TikTok accounts VoxVulgi already downloads for you" |
| "Items from linked archives land on the calendar by upload date, marked 'by date'" | Two internal words | "Their posts land on the calendar on the day they were posted, marked 'by date' until you say yes" |
| "The old job's 456 events" | Which job? | "the 456 events your last scrape job listed" |
| "Questions for agents." (step 10) | Says nothing | "Agents help: VoxVulgi asks them questions (where else is she posted? which event is this?) and they send it picture links." |
| "read to its end past that event's date" | Hard to parse | "VoxVulgi has read every place it can reach, back to before that day" |
| "Partly: archive starts 2024-03. Nothing more possible until reading X is allowed." (mock) | Two reasons mixed; X has nothing to do with an archive's start | "Before her archives start (March 2024)" (see `quality-of-life`) |
| "What you do with agents now" | Agents can do nothing until step 10 | "From step 10 on: …" plus "Until then, VoxVulgi does not use agents; old scrape jobs stay stopped." |
| "Version one proves the method" | Abstract | "The first version shows the method works, so X can be added safely next." |
| "hand-off to Facial with decisions coming back" | "decisions" is vague | "what you keep or cull in Facial shows up in VoxVulgi" |
| "About 2.2 million leftover files, mostly raw video frames" | Unverified: 1.48 million of them are uncounted (`unverified`, `migration`) | "About 2.2 million other files (raw video frames and working files) stay where they are, untouched." |
| "New and adopted pictures" | "adopted" is internal | "New pictures and the old ones brought in" |
| "The safety copy holds Sourcebook's facts" | "facts" vague | "holds people, events, tags, notes and which picture belongs where" |
| "Every old 'exhausted' claim is dropped." | Unclear | "Old notes saying a site was 'finished' are not trusted; VoxVulgi checks again itself." |
| "follows each site's rules for robots" | Unknown term | "follows the rules each site publishes for automatic visitors" |
| "Ten questions are near the end." | They will not find them | Questions directly after Part 1 |
| Year-strip legend "O many o some . none * announced" | Fine, keep | |

Missing from Part 1, one line each: every screen has a "?" help page; tags put on a video here are the same tags the Instagram and TikTok pages get later; agents can suggest upcoming appearances, which arrive unconfirmed.

</topic>

<topic id="document-shape" summary="Exact shape of the one file the operator opens">

# Shape of the final document

One file, read top to bottom; the operator can stop after the questions.

| Part | Content | Limit |
|---|---|---|
| **First screen** | Title "Sourcebook: the plan". Three lines: what it is ("a book per person: pictures, videos, a calendar, and where VoxVulgi looked"). What you see first: "a real gallery, then tags and notes, then her book, then the calendar". What we need: "8 questions on the next page; 'all defaults' is fine. After the calendar step we stop and you try it." One warning: "Reading public sites can get your home connection blocked for a while; VoxVulgi stops at the first sign." | 150 words, no table, no sketch |
| **Part 1. For you** | What you get; the ten steps in three parts with "you try it" stops; two sketches only (Gallery with the viewer, Calendar); how "dug" works (2 sentences); agents from step 10 (3 sentences); will not do yet (5 lines); cost and risk (5 lines); after version one (1 line); "Where we changed your idea" (3 lines: the calendar fills as digging runs; pushing agents was never the fix, VoxVulgi reads by itself; your own subscriptions are now sources) | 900 words including both sketches |
| **Questions** | The 8 below, then "Decided for you" | 350 words; at most 8 told lines |
| Stop line | "You can stop reading here. Everything below is for the team and agents." | 1 line |
| Part 2. The plan | Internal glossary first; method, agents, bridge hardening, delivery, Milestone 3, migration, risks | 2,500 words |
| Appendices A to G | As in v3; the Subject and New sketches move into Appendix A | 400 words each |
| Back matter | Decisions, gaps, quality of life, unverified, coverage, research basis | No limit; never read by the operator |

The screen-word half of the glossary is dropped; the words are explained where they first appear in Part 1.

</topic>

<topic id="questions" summary="Ten v3 questions judged; final list of eight">

# Questions

## The ten in v3, judged

| v3 # | One line? | Default? | Changes the plan? | Verdict |
|---|---|---|---|---|
| 1 first subject | Yes | Yes | Yes: sketches, first sites, which old pictures | Keep |
| 2 name | Yes, with example sentences | Yes | Label everywhere | Keep |
| 3 why meaningless names | Barely; "privacy vs tidy" is abstract | Yes | Where the safety copy lives; readable copy | Keep, plainer |
| 4 home connection blocked | Yes | Yes | Most: "no" removes public-site digging | Keep, first |
| 5 X through your account | Yes | "Ask me later" | Only the order after version one | Keep, low |
| 6 how many subjects | Yes | Yes | Hardly: building the list for dozens costs nothing extra | Team decides: built for dozens |
| 7 where you hear about appearances | Yes | Yes | No: the one-line add and paste already cover every channel in packet 5 | Cut; told: paste from anywhere |
| 8 three older jobs | Yes | Yes | Order after version one | Merge with 9 |
| 9 old video frames | Partly ("frames" is technical) | Yes | Order after version one | Merge with 8 |
| 10 beside or after open work | Only if it is said what that work is | Yes | Start date; pace is the operator's call | Keep, plainer |

**Missing and plan-changing:** the operator said "calendar first"; v3 puts the calendar at step 5 and the gallery at step 1. The reason is good (calendar rows show gallery pictures; a person must exist before her calendar), but it reverses their words, so it must be asked, with the reason.

## Final list (8), most plan-changing first

| # | Question | Default | What changes |
|---|---|---|---|
| 1 | Reading public sites can get your home internet blocked for hours or days, other browsing included. VoxVulgi stops at the first sign. Accept that risk? | Yes | If no: no public sites in the first version; only your own subscriptions and links agents send |
| 2 | Who is the first person? | The idol of your newest scrape job | The sketches, the first sites, which old pictures come in |
| 3 | You said calendar first. We put the gallery first because calendar rows show its pictures; the calendar is step 5. OK? | Yes, gallery first | If no: calendar moves to step 2, without pictures on its rows until the gallery lands |
| 4 | Which name: Sourcebook, Chronicle or Sourcing Desk? ("It's in Karina's Sourcebook") | Sourcebook | The word on every screen; costly to change later |
| 5 | Start now, next to the VoxVulgi fixes still in progress (sign-in and database work), or after they are finished? | Now, next to them | Start date |
| 6 | The meaningless file names: is it so that nobody opening your folders can tell who is in them? | No, just neutral and tidy | If yes: the safety copy stays on another disk and the "readable copy" button warns before use |
| 7 | After the first version, bring in the kept pictures of your three older scrape jobs, and later their kept stills from videos (hidden unless you ask)? | Yes, newest job first | If no: they stay in the old folders |
| 8 | Later, should VoxVulgi read X fan accounts through an X account of yours? That account can be locked for good. | Ask me again after I have used the first version | Until then fan accounts stay "out of reach" |

**Decided for you (told, not asked):** the order follows the measured picture count; "Normal" thoroughness; a new site needs one yes from you; agent suggestions never change a colour; VoxVulgi must be open with automatic checking on; your Obsidian notes are read, never changed; pictures and the safety copy go on the data disk; the list of people is built for dozens.

**Total the operator is asked:** 8 here, plus two later stops ("try the first part", "confirm what comes next") and a yes per new site in use. Under 20 everywhere.

</topic>

<topic id="name" summary="The three names said aloud for four kinds of subject; verdict">

# The name

| | Idol | Adult performer | Fashion house | Design studio |
|---|---|---|---|---|
| Sourcebook | "Open Karina's Sourcebook; the MMA pictures are in her book." | "Riley's book has 40 new scenes." | "The Dior book has the spring show." | "Put it in the studio's book." |
| Chronicle | "Karina's Chronicle shows the MMA." | "Riley's chronicle" reads like a biography | "The Dior chronicle": fine | Fine |
| Sourcing Desk | "It's on the Sourcing Desk, under Karina": a workplace, not her | Cold | Sounds like a supplier-buying team (UNVERIFIED as a trade term) | Same |

Chronicle says "timeline" only; the gallery and the record of where VoxVulgi looked do not fit it. Sourcing Desk names the work, not the person, and "her desk" does not work. Sourcebook gives the short form "her book", which the plan already uses on screen. In design and architecture, "sourcebook" already means a reference collection (examples: *The Materials Sourcebook for Design Professionals*, Thames & Hudson; *By Design: a graphics sourcebook*, HathiTrust record 007961391), so it carries over to the later users.

**Verdict: Sourcebook.** Line for the plan: *"Sourcebook: one book per person or brand, holding the pictures, the calendar and where each picture came from. It reads naturally as 'it's in her book' for an idol, a performer, a fashion house or a studio."*

</topic>

<topic id="quality-of-life" summary="Passing remarks honoured; three cheap changes">

# Passing remarks and quality of life

| Remark | v3 | Verdict |
|---|---|---|
| Calendar for announced appearances: name, place, time | Who/What/When/Where add line; "Tomorrow" in both time zones; paste a link or screenshot | Honoured. Part 1 should add "agents can suggest upcoming appearances; you confirm" |
| See what agents did | New tab, trust line, "reject everything this agent sent today" | Honoured, but one packet after digging starts |
| Gallery revamp | New gallery is step 1; videos play in it; old page switches first after version one | Honoured |
| Tags reach videos, Instagram, TikTok | Tags on any library item, videos included, from step 3; archiver pages after version one | Honoured in data; Part 1 does not say so |
| Notes under images | Under the picture and the video; caption line on tiles | Honoured |
| Facial keeps sorting | No sorter; hand-off folder; "Facial's decisions do not come back yet" | Honoured |

**Three cheap changes, no new mechanism:**

1. **Calendar opens first, showing only what matters.** Print `ui_frontend.md` decision 1 (opens on Calendar once it exists, on New once that exists). Default calendar view: events with pictures, plus upcoming ones; one toggle "Show all 456 from the old list". Without that filter, the first calendar they see is hundreds of grey "unconfirmed, no pictures yet" rows. This uses the existing filters.
2. **Events older than her archives are grey: "Before her archives start (March 2024)".** This reverses decision 4. Amber should mean "VoxVulgi still has work it can do here". On her pre-2024 events Dig deeper is hidden and nothing can change, so amber there brings back the wall the round 2 complaint was about. It is a display change only; the colour rule keeps working the same way for every source.
3. **Ship the New tab's three sentences and its waiting lines inside packet 9.** The first time VoxVulgi digs by itself, the result must be visible on screen, not in the Image Archive source list. Packet 10 keeps the notification, pause and Dig deeper.

Cut: step 2 from the "what you see" list (one line instead, see `part-1-aloud`).

</topic>

<topic id="first-week" summary="What would frustrate or confuse in the first week">

# First-week frustrations in v3

1. **Starting an agent during the first part.** Part 1 says "start an agent and say: do the Sourcebook tasks", but nothing exists for it until packet 12. The operator will try it after step 1 and the agent will fail. Fix: "from step 10".
2. **The amber wall.** Her debut, early stages and everything before her archives start would be amber "Partly" with no button. Fix: quality-of-life change 2.
3. **A calendar of 456 grey rows.** Only 182 can be confirmed in bulk; 90 stay folded. Fix: quality-of-life change 1.
4. **5,300 old pictures on "No event yet".** Their main collection arrives mostly unplaced. Placing them one by one through "Add to event" over hundreds of events is the tedium they wanted to escape. Fix within the existing date rule: sort the shelf by date and show the nearest event beside each date group, so one click places a group. The rule (event day to two days after) already exists.
5. **A group channel fills her book with other members.** `ui_frontend.md` says Hide is how she trims it. For a group with four members that means hiding about three-quarters of it. Part 1 must say it plainly ("a group channel brings the whole group; hide what is not her"), because no check of who is in a picture exists.
6. **Nothing happens while VoxVulgi is closed.** If they close it at night, the New screen must say "VoxVulgi was closed from 23:10 to 09:00; nothing was read", or they will think digging is broken. That is one sentence from the existing app start time; no new mechanism.
7. **They cannot find Karina in Explorer.** This is told in Part 1, but the "Make a readable copy" button comes at step 6. Until then the files keep their old names (the first part does not rename anything), so the warning belongs at step 6, not in the general costs.
8. **No date at all.** Packet order without any sense of size makes "step 8" feel infinitely far. The grouping in `part-1-aloud` (three parts, two "you try it" stops, digging is the biggest step) fixes it without inventing dates.

</topic>

<topic id="sources" summary="What I read">

# Sources

Read: `context/00_team_brief.md`; `round_3/SYNTHESIS.md` (all); `round_2/critique_operator_advocate.md`; `round_3/00_lead_directive.md`; `round_3/ui_frontend.md`; `round_3/workflow.md`. Part 1 word count measured on SYNTHESIS lines 13 to 103.

Web, for the name: Merriam-Webster "source books" (https://www.merriam-webster.com/dictionary/source%20books); Thames & Hudson, *The Materials Sourcebook for Design Professionals* (https://www.thamesandhudson.com/products/the-materials-sourcebook-for-design-professionals); HathiTrust, *By design: a graphics sourcebook* (https://catalog.hathitrust.org/Record/007961391). Not checked: whether "sourcing" in fashion means buying materials (marked UNVERIFIED above).

NOT_INSPECTED: the operator's library, subscriptions, and which idol job 0007 covers.

</topic>
