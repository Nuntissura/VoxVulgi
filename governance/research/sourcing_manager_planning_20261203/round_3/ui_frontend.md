---
file_id: sourcing-manager-planning-20261203-round-3-ui-frontend
file_kind: research_report
updated_at: 2026-12-03
role: ui_frontend_researcher
round: 3
authority: none (planning input; code and governance files are canonical)
---

<topic id="decisions" summary="Final UI decisions for this round">

# UI / front-end, round 3

## Decisions

1. **Tabs:** New (from the dig packets) · Calendar · Gallery · Subjects. "Pictures" is renamed **Gallery** because it now shows videos too. The page opens on the last tab used; the first time on Calendar once it exists, on New once that exists.
2. **Linking an archive (M1)** happens on the Subject page, by picking from the YouTube, Instagram and TikTok subscriptions VoxVulgi already has. Nothing in the old archiver pages changes. Packet 3.
3. **Videos are first-class in a book.** A video tile shows a play mark and its length; the viewer plays it with the existing inline player (`MediaLibraryPlayback.tsx`), with today's fallback "Open in your player" when the format will not play. Tags and notes sit under a video exactly as under a picture. Slideshow skips videos. Packet 3.
4. **Calendar rows carry up to four small tiles** plus "87 pictures · 3 videos". Items that arrived through a linked archive are placed by upload date and carry a "by date" mark until confirmed, with one bulk "Confirm" per event. Packet 4.
5. **Year strip, one meaning each:** dot size = how many pictures; dot colour = how far dug. Before digging exists every dot is neutral.
6. **Event colour (M2), display side.** Colour is computed over the sources VoxVulgi can read today. Out-of-reach sources are a separate plain marker with a count. Exact rule in `colour-rule`.
7. **"Dig deeper" disappears where nothing more is possible** and is replaced by the sentence "Nothing more VoxVulgi can do until X is allowed".
8. **Albums are a kind of tag** (`album`), operator-only. "Add to album" applies it; the Album filter lists it. No table, so albums are no longer the first thing to drop. No manual ordering inside an album.
9. **Suggested tags (M7)** show only under the item as dashed chips with Accept and Dismiss. They never appear in the tag filter, suggestions, the Find box or counts.
10. **Find box** is labelled "Find in these pictures" (search across all notes was cut).
11. **Attachments (M15):** Ctrl+V on an event attaches a link or a screenshot. No text reading. In the agent packet an agent may read it and propose fields; they arrive "unconfirmed".
12. **Windows notification (M15)** on by default, only for "waiting for you". It needs `tauri-plugin-notification` (2.8.1, Apache-2.0 OR MIT; not a dependency today, `src-tauri/Cargo.toml:21-25`). One per waiting item, at most one an hour, never in a hidden proof run, never raises the window.
13. **Tiles never write the database.** Today's "ensure thumbnail" takes the store's write lock (`lock_trial_work`) to save the path after each new thumbnail (`surreal_parity_library.rs:490-493, 507-512`). The tile address derives the file name from the item id, so a first-time screen causes no writes.
14. **Old labels are shown as plain text only.** `src` contains no `dangerouslySetInnerHTML` or `innerHTML` (grep: 0). A guard test keeps both out of `src/features`. Labels are never turned into links and are marked "from old job, unconfirmed".
15. **Each tab has a "?"** that opens its manual topic in place.
16. **Cut from version one:** "Not her", drag onto an event (the "Add to event" button stays), Compare, month grid.

</topic>

<topic id="colour-rule" summary="M2: the display rule for event colour">

## Colour of an event (with workflow)

Every listed source of the subject is in one of three groups:

- **Readable today:** a linked archive, or a public site with a shipped profile.
- **Out of reach:** listed, but VoxVulgi has no way to read it yet (fan accounts on X, boards, sign-in sites).
- **Proposed:** suggested by an agent, not yet test-read. Counts for nothing (M8).

Only readable sources that existed at the event's date decide the colour:

| Shown | When |
|---|---|
| Grey, "Not started" | No readable source has been read past the event's date. Also when no readable source exists: "No source VoxVulgi can read yet" |
| Amber, "Partly" | At least one read past the date; another not yet, or a read was cut short, or links remain unfetched |
| Green, "Dug · N sources" | Every readable source was read to its end past the date; N is at least 1 |
| Red "!", "Waiting" | A readable source refused us or needs you. Shown on top of the colour, with a sentence |

Beside the colour, in plain grey text and never coloured: **"21 out of reach"** and, if it proves cheap, **"12 mentioned, not listed"**. A link on a refused host parks under "out of reach" and does not hold the colour.

The first subject, realistically: the old job's 21 fan accounts are all out of reach. Green is reachable only over linked archives and whichever public sites answer. So the honest common line is "Dug · 2 sources · 21 out of reach", and events older than every readable source stay grey.

</topic>

<topic id="wireframes" summary="Final Part 1 wireframes, reachable states only">

## Final wireframes

Numbers and archive names are examples (the operator's subscriptions and library size are not inspected); packet 0 replaces them with measured ones.

```
GALLERY
+------------------------------------------------------------------------+
| Sourcebook:  Calendar  [ Gallery ]  Subjects                        ?  |
| Showing: [Karina v] [Any event v] [Tag v] [Album v]                    |
|          (All) (Pictures) (Videos) (Favourites) (Hidden)               |
| Find in these pictures____      Size --o--      Slideshow     1,204    |
| [img] [img] [>3:12] [img] [img] [img]                                  |
| [img] [IMG] [img]   [img] [>0:45] [img]     caption line if noted      |
| 3 selected | Favourite Hide Tag[__] Add to book  Add to event  Add to  |
|            | album                                              | Undo |
+------------------------------------------------------------------------+
VIEWER (fills the window, dark)
| [<]            large picture, or the video with its controls   [>] [x] |
| Note: [ write here; "saving..." then "Saved"_____________________ ]    |
| Tags: (outfit: red gown x) (album: best x) [+ add]                     |
|       suggested: (shot: full body)  Accept  Dismiss                    |
| From: Karina > MMA red carpet > aespa official (YouTube) > open page   |
| [Favourite] [Hide] [Everything from this source]   12 / 87    [Undo]   |

SUBJECT
+------------------------------------------------------------------------+
| [portrait] KARINA (aespa)   also known as...   born YYYY-MM-DD  [Edit] |
| Note: [_____________________________________________________________]  |
| 1,204 pictures | 96 videos | 471 events | next: MMA, 14 Dec            |
| Archives you already have                    [Link an archive]         |
|  aespa official    YouTube    96 videos   checked 2 h ago   [Unlink]   |
|  an Instagram account         410 posts   checked 1 d ago   [Unlink]   |
| [Open calendar]  [Open gallery]                                        |
+------------------------------------------------------------------------+

CALENDAR
+------------------------------------------------------------------------+
| Karina v                                           Today: 3 Dec     ?  |
| Add: [ karina 14 dec mma seoul____ ]                                   |
|      Who [Karina] What [MMA] When [14 Dec 2026] Where [Seoul]   Save   |
| 2024 ..o..O..o...o.O.....o..O...   O many  o some  . none  * announced |
| 2026 ..o..O..o...o.O..[today] *  *                                     |
| Tomorrow   MMA red carpet   Seoul 19:00 (11:00 your time)  announced   |
|            [link] [screenshot]                                         |
| 2024-11-30 MMA red carpet   [img][img][img][>]   87 pictures 3 videos  |
|            12 placed by date            [Confirm 12]                   |
| 2024-10-02 Airport (unconfirmed, from old job)     no pictures yet     |
+------------------------------------------------------------------------+

NEW (while you were away)                           since yesterday 22:10
+------------------------------------------------------------------------+
| VoxVulgi looked through 3 sources and found 46 new pictures for        |
| 5 events. 1 thing is waiting for you.                                  |
| ! Waiting: one site refused us; next try 14:20.              [Details] |
| (green) MMA red carpet  Dug, 2 sources, 21 out of reach                |
|         12 -> 31   [img][img][img][img]                         [See]  |
| (amber) Airport         Partly: one site not finished    [Dig deeper]  |
| (grey)  Fan sign        Not started. Nothing more VoxVulgi can do      |
|         until X is allowed.                                            |
| Next 7 days: MMA red carpet, 14 Dec                                    |
| 4 questions wait for an agent. Pictures you found that we missed: 0    |
| I found one you missed: [ paste a link________ ]                       |
| How thorough: ( Quick ) (*Normal*) ( Everything )  [Pause all] Details |
+------------------------------------------------------------------------+
```

"Link an archive" opens a searchable list of existing subscriptions. Linking changes no file and starts no download; the existing archiver keeps fetching as before. A group channel linked to one member shows the whole channel in her book, marked "from a group channel"; Hide is how she trims it.

</topic>

<topic id="tiles" summary="Tile numbers agreed with runtime">

## Tile numbers (with runtime)

| Item | Value |
|---|---|
| Tile file | JPEG, up to 480 px wide, from the existing generator, which accepts any output folder (`ffmpeg.rs:200-205`) |
| Cache | Its own folder on the data disk, a setting, 5 GB (about 125,000 tiles at the 40 KB runtime measured). Today's cache is full at 512 MiB with 12,665 files |
| Workers | 2 on view; 1 ahead of view at 5 a second for two screens |
| Requests | After 120 ms without scrolling; 8 in flight; cancelled when a tile leaves |
| Locks | Read in source, not run: no permit or lock is held while ffmpeg runs (`surreal_desktop_mode.rs:341-348`, `surreal_parity_library.rs:451-493`); no row write per tile (decision 13) |
| Target | A screen of 60 known tiles in 1 s; a first-time screen of 60 in 3 s |
| If too slow | Still pictures are decoded in-process on CPU; ffmpeg stays for video |
| Calendar | Four tiles a row, visible rows only: the same budget as one gallery screen |

The tile code needs a home: one small crate from packet 1, which settles scope contradiction 11. Architecture names it.

</topic>

<topic id="spikes" summary="Spikes owned by UI, with pass values">

## Spikes (packet 0, throwaway worktree, isolated hidden profile)

| # | Measured | Passes when | If it fails |
|---|---|---|---|
| U1 Grid snapshot | 200 tiles through the tile address; capture with `useCORS` | At least 95% of visible tiles contain picture pixels | Tiles for snapshots go through a batched IPC read; decision 3 of draft v2 reopens |
| U2 Tile speed | Known and first-time screens of 60 tiles, 2 workers | Known: 1 s or less. First-time: 20 tiles a second or more | 8 to 20: in-process decode for stills in packet 1. Under 8: packet 1 grows by that work before its contract |
| U3 Scroll | 10,000 tiles scrolled end to end and back | No `freeze_detected` row; repeat requests answered in 5 ms median | Add a small in-memory cache in the handler |
| U4 Video | One MKV and one MP4 from the library in the viewer | "Can play" within 3 s for each, or the fallback line appears | Viewer shows the poster and "Open in your player" only |
| U5 Paste | Ctrl+V of a screenshot | Image bytes arrive, up to 10 MB, within 1 s | Attach by file picker |
| U6 Notification | Toast while the window is minimised | Foreground window unchanged; none in a hidden proof run | In-app line only; operator question changes |

</topic>

<topic id="manual-topics" summary="Manual topics for Milestone 1 screens">

## Manual topics, Milestone 1 (with agent tooling)

One plain topic per screen, each at most 120 words, added by the packet that ships the screen. A test asserts every tab's action id appears in a topic.

1. **Sourcebook: what it is and the words** (packet 1).
2. **Gallery:** size, viewer, slideshow, favourite, hide, undo, find; videos (1, 3).
3. **Tags, albums and notes:** under the picture; suggested tags stay out of filters until accepted (2).
4. **Subjects and their book:** add a subject; link an archive you already have; what linking does not do (3).
5. **Calendar:** the add line, unconfirmed events, "placed by date", attachments, events from your notes are read-only (4).
6. **For agents: reading these screens:** page id, tab and tile action ids, the scroll region; screen proof only on an isolated profile (1).

Pictures and step lists in the manual need a renderer change; later.

</topic>

<topic id="media-library-switch" summary="Milestone 3 outline: the main Media Library on the new gallery">

## Milestone 3, first item: the Media Library switch

Starts when WP-0354 is closed and the operator has used the new gallery. Three packets, each "move and re-point in one commit", test count never drops, and a ratchet test lets `LibraryPage.tsx` only shrink.

| Packet | What moves | Tests |
|---|---|---|
| A. Shared filter out | `canonicalLibraryPredicates` and the collection wiring become a plain module used by the Media Library, the Instagram gallery and the TikTok list. No visible change | The three "cut out and run" tests import the real function instead of parsing the page. A helper re-aims every "text absent" check at all of `src`, so it cannot pass by accident |
| B. Media Library on the gallery | A thin page composes the new grid plus the kept list layout for video and audio; category buttons, saved views, delete and redownload with today's in-window question, reveal with clipboard fallback. Favourites move into the store with a one-time import. Spec lines `:674` and `:202-203` change here. The big page loses its Media Library block (`LibraryPage.tsx:6616-6970` and its state) | The 7 Media Library tests are re-pointed: selection wording, deleted-file options, paging wiring, request ids, reveal fallback, delete only through the checked path, title provenance |
| C. Archiver pages | Tag and note fields in the archiver tabs; Instagram gallery and TikTok list drawn by the same grid | Those of the 12 archiver tests that pin the two galleries |

Proof for B at the app boundary: old saved views open; "select all N" equals the backend count; the delete question appears and cannot be confirmed by an agent; snapshots of grid and list.

</topic>

<topic id="critics" summary="Round 2 critic points aimed at UI">

## Critic points

| Point | Answer |
|---|---|
| Advocate: no "Add to book"; no screen for videos; nothing lands on the calendar by itself | Fixed: decisions 2, 3, 4 |
| Advocate: strip has two meanings; albums missing; stale lines in the landing sketch; trust line and "next 7 days" dropped | Fixed: decisions 5, 8; wireframe |
| Advocate: amber says nothing; Dig deeper trap | Fixed by M2 and decision 7 |
| Advocate: calendar first; pictures on rows; help per screen | Accepted: decisions 1, 4, 15 |
| Advocate: real pictures before the operator reads | Packet 0 delivers a clickable mock of these five screens |
| Red team 2 colour; 8 saves and the window | `colour-rule`; "saving…" until confirmed, saves never on the window thread (M10, runtime's proof) |
| Red team: scraped text reaches Milestone 1 | Accepted: decision 14 |
| Scope 6, 11, 12 | Decision 10; tile crate; decision 3 |
| Scope: suggestions would match today's search | Decision 9; the storage side is data model's |

</topic>

<topic id="appendix" summary="Final Appendix A text">

## Appendix A. UI (final text)

- One new page with four tabs: New, Calendar, Gallery, Subjects. No side rail, no inspector, no month grid, no compare. The page does not scroll; the grid or list is the only scroller, because snapshots capture from the top of the page.
- Gallery shows pictures and videos of the library. Everything about an item sits under it in the viewer: note, tags, where it came from. Every key has a visible button; every change has undo; delete is not offered.
- A subject's book fills three ways: by hand ("Add to book"), by linking an archive VoxVulgi already has, and later by digging. Linking adds no fetching.
- Calendar rows show small tiles and counts. Items placed by upload date are marked until confirmed. Old-job events arrive unconfirmed.
- Colour is computed over sources VoxVulgi can read today; out-of-reach sources are a grey count beside it. Green always says how many sources.
- Albums are a tag kind. Suggested tags stay out of every filter until accepted.
- Tiles: existing 480 px generator, own 5 GB cache on the data disk, served by item id, no database write per tile.
- Page rules: no agent event changes tab, scroll, selection or focus; new results appear as a "46 new" pill; "Saved" only after the store confirms; old labels are plain text.
- The 19 tests that read the big page as text stay untouched in version one. Seven pin the Media Library or its shared filter; twelve pin archiver tabs. The switch is the first item after version one, in three packets.
- Unverified until packet 0: snapshot of a picture grid, tile speed, video playback in the viewer, paste, notification focus.

## Not inspected

How many pictures and videos the library holds; where the upload date of an archived item is stored; whether a "same post" query exists (the "Rest of this post" button is therefore left out of the final wireframe).

</topic>
