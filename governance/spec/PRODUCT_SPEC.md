# VoxVulgi — Product Spec (Rebuild; Cross-Platform; Local-First)

## Sourcebook subjects, linked subscriptions and books (WP-0361)

Packet 5 of Sourcebook (VV-0356-POLICY-001 onward). Operator 2026-12-03: "All defaults" (plan decision O1), "Name, date, location and other meta data should be held by vv, and shown in the gallery, together with its notes and tags." (O5) and "I want all images from predebut to current time." (O2); 2026-12-04, relayed by the lead: "start packet 5". Plan: `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md` delivery table row 5 ("Subjects, linked subscriptions, per-book hide"), topic linked-subscriptions, decisions F8 and E11, and gate G3. Contract: `governance/workflow/work_packets/WP-0361_SOURCEBOOK_SUBJECTS_v1.json` (decisions `D-2026-12-04-wp0361-*`, all confirmed by the lead in `D-2026-12-04-wp0361-lead-confirm`, which also settles open decisions 1 to 7 with their defaults; its `interface` block holds the exact values); refinement: `WP-0361_SOURCEBOOK_SUBJECTS_v1_REFINEMENT.md`. Design: `TECHNICAL_DESIGN.md` VV-0361-TD-001 onward. Mock-up (a guide for the frontend, not an operator gate): `governance/mockups/WP-0361/subjects_and_books.html`. Screen words are those of plan Appendix A ("Subject", "Source", "Picture", "Video", "Tag", "Album", "Note", "Favourite", "Hidden", "Safety copy") and the contract's own ("Who", "From", "Hide from this book", "Show in this book again", "Everything from this source", "Not found in your subscriptions", "Update now"). Where a rule below amends an older rule it names that rule; the older text stays as written.

- [VV-0361-POLICY-001] A subject is a person, a group, a brand or "other" (anything else, such as a show). Each subject has an ordered list of names (the first is its display name, the others are shown as "also known as"), a begin date, its member links and a note. This makes VV-0356-POLICY-001's "a person, group or brand" concrete and adds the kind "other". No portrait, gender, area or ids of other databases in this packet (lead decision subject-model).
- [VV-0361-POLICY-002] Names: a subject has 1 to 32 names, each stored and matched like a tag name (VV-0360-POLICY-003): composed form, trimmed, every run of white space one space, 1 to 64 characters; a control character, a line or paragraph separator or U+FFFD is refused with one plain sentence that says "name", not "tag"; letter case and composed or decomposed form are ignored, so a Hangul name typed either way is one name. Two names of one subject that match each other are refused. Names are not unique across subjects: two people may share a name, and lists show a person with her groups in parentheses ("Summer (ODD YOUTH)"). Creating a subject whose display name an active subject of the same kind already has answers "A person named Summer exists (ODD YOUTH). Make another?" and makes the new one only when the operator confirms (lead decision names-and-matching).
- [VV-0361-POLICY-003] Each name carries the switch "Use to find her in titles", on by default. Every name the operator enters is approved (agents' proposals arrive in packet 15 and never reach this list); only names with the switch on are used to find a subject in titles, so a common word such as "Summer" can stay her display name while title matching is off for it. Where a name begins or ends with a letter of a script written with spaces (Latin and the like), it must stand as a whole word there: "summer" matches "ODD YOUTH Summer fancam", "SUMMER", "Summer's" and "[4K] summer" but not "summertime" or "Summerfest". In Hangul, Han, Hiragana, Katakana and Thai a name matches anywhere, because Korean particles attach to names: "써머" matches "써머가" and "오드유스써머". Letter case and composed or decomposed form are ignored.
- [VV-0361-POLICY-004] Only titles are read: an item names a subject when its title as the gallery shows it, the provider's original title or the library title names the subject. VoxVulgi keeps no descriptions (no table of its database holds one, checked 2026-12-04), so "its title or description" in VV-0356-POLICY-016 reads "its title" until an archiver stores descriptions; the manual says so in one sentence. This amends VV-0356-POLICY-016.
- [VV-0361-POLICY-005] The begin date means born for a person and formed for a group or brand. It is a year, a year and month or a full date ("2004", "2004-02", "2004-02-29"), a real calendar date between 1900 and 2100 ("2003-02-29" and "1899" are refused). It is only shown: it is never used to compute or show an age or to filter, and there is no age filter anywhere (O2, VV-0356-POLICY-013).
- [VV-0361-POLICY-006] A subject's kind can change only while no member link contradicts the new kind: a person who is a member of a group, and a group with members, keep their kind, and the change is refused with one plain sentence.
- [VV-0361-POLICY-007] Members: only a person can be a member, and only of a group; a person may be in several groups; a group holds at most 50 members; a group cannot be a member of a group, and nothing is a member of a brand, of an "other" subject or of itself. "×" on a member removes her from the group: the link is detached and kept, never deleted. Membership dates, former members, roles and sub-units are not in this packet; a former member's link stays until the operator removes it (lead decision members).
- [VV-0361-POLICY-008] Linking: on the subject page, "Link a subscription…" lists the operator's existing YouTube, Instagram, TikTok and Image Archive subscriptions, and the ones the operator ticks become the subject's sources. Linking only reads the archiver's records: it starts no download and no refresh, changes no subscription, setting, folder or schedule, and nothing on the archiver pages changes. Image Archive subscriptions are linkable too, read-only like the others; Sourcebook's own owner-marked image sources arrive with packet 12. This amends VV-0356-POLICY-015 (image subscriptions join YouTube, Instagram and TikTok) (lead decisions sources-and-links, archiver-reads).
- [VV-0361-POLICY-009] A source is one profile link (a service and the account's canonical link), not one subscription. The same channel subscribed twice (the http and https rows found by spike 2) is one source and its items count once; a YouTube channel's shorts and its videos are two sources because they hold other items; letter case never splits a YouTube handle or an Instagram or TikTok username; an Instagram account's reels are a source of their own. A source may be linked to several subjects, and a channel linked to a group and to one member counts as that member's own source. A subject holds at most 64 sources. The link list marks "subscribed twice" where two subscriptions share one profile link.
- [VV-0361-POLICY-010] "Not found in your subscriptions": a linked source whose subscription is gone (deleted on the archiver page, or a YouTube channel that changed its handle, since VoxVulgi's YouTube rows carry no channel id) shows this state on the subject page and keeps its items in the book until the operator unlinks it (operator question 2, settled with its default). An Instagram or TikTok account that changed its username stays linked once its subscription carries VoxVulgi's canonical profile id. A subscription that lists fewer items than before (the operator removed a video from the archive) takes those items out of the book at the next update.
- [VV-0361-POLICY-011] Which items are in a book ("member only when named"): an item belongs to a subject's book when (1) it comes from a source linked to that subject (a person's own channel or a fan channel, a group's channel to the group, a brand's account to the brand); or (2) the subject is a person, the item comes from a source linked to a group she is a linked member of, and its title names her (VV-0361-POLICY-003); or (3) the operator added it. So a group video naming two members is in both members' books and in the group's; a group video naming no member is only in the group's book; a member's own channel fills her book with every item, named or not. Only items with an available library item are shown; members not downloaded yet are counted ("Not downloaded yet") and not shown. This makes VV-0356-POLICY-016 concrete for packet 5 and replaces the round_3 wireframe's whole group channel in every member's book (plan F8; lead decision members).
- [VV-0361-POLICY-012] Instagram stories: VoxVulgi's records do not yet tell a story from a post or reel, so in this packet every member item of an Instagram subscription enters the book (open decision 6, settled with its default); leaving stories out, as VV-0356-POLICY-016 says, waits for a field that tells them apart, and the manual says so. This amends VV-0356-POLICY-016 for this packet.
- [VV-0361-POLICY-013] Keeping a book up to date: a book is updated in the background when a source is linked or unlinked, a member is added or removed, a person's names or their switches change, and when the book opens (the Subject filter chosen or the subject page opened), on opening at most once per subject in 10 minutes and never in Safe Mode; "Update now" on the subject page updates it at any time, also in Safe Mode. The view shows the book as it is at once, the status line reads "Updating this book… N new", and the view refreshes when the update ends. An update that finds nothing new writes nothing. A book holds at most 50,000 items; an update that would pass that stops with "This book would pass 50,000 items; unlink a source first." The window, the viewer and the agent bridge stay live during an update. This makes plan decision E11 concrete (lead decision sync).
- [VV-0361-POLICY-014] Unlink: "Unlink" takes that source out of the subject's book and, for a group, out of its members' books; an item stays only while another of its reasons holds (another linked source, a group source whose title names her, or the operator's add), and an item that leaves keeps its "Hide from this book" mark should it come back. Unlinking writes only Sourcebook's records, and the subscription keeps downloading as before. There are no placements on events before packet 6, so VV-0356-POLICY-017 ("Unlinking a subscription removes only that source's unconfirmed placements") applies from packet 6 (WP-0362) on; this amends VV-0356-POLICY-017 for this packet.
- [VV-0361-POLICY-015] Upload and download dates: an item's upload date is read from the archiver's records (the provider's metadata, else the subscription's item list). A book lists its items by upload date, newest first, and an item without an upload date sits at its download date. The viewer shows "Uploaded 2025-11-30" or "Downloaded 2026-03-07 (upload date unknown)", in the computer's local time zone; in a book view a tile caption shows the book date followed by "up" (uploaded) or "dl" (downloaded). An item whose upload date arrives later moves to it at the next update. Nothing in this packet places an item on an event or marks it "By date": placement by upload date on confirmed events is packet 6 (WP-0362), which uses spike 8's result (lead decision upload-dates-and-spike-8).
- [VV-0361-POLICY-016] Spike 8 measures, per subscription and provider, how many downloaded items carry an upload date and how fast the members read, on a read-only copy of VoxVulgi's database (about 4.1 GB on D:, the method of packet 0) taken only while VoxVulgi is closed (operator question 1, settled with its default yes); if VoxVulgi is running the spike waits and reports instead of copying; nothing in the live profile is opened or changed, and the copy is kept until the operator decides. It passes at 95% of downloaded items dated and reads under 300 ms per 1,000 members. Spike 2 expects a fail for YouTube (388 of 1,291 dated); then packet 6 places undated items by download date, marked so, and this packet's display rule already handles both. If the operator says no, spike 8 runs on test data only and stays open.
- [VV-0361-POLICY-017] "Hide from this book" hides an item in one book only: it stays in the gallery, in every other book and in the Media Library; "Show in this book again" brings it back; each change has Undo in this session, like "Hide everywhere" (VV-0359-POLICY-005). Updating a book never changes it, and "Hide everywhere" still hides an item from every book. The screen words are "Hide from this book" and "Show in this book again" because books belong to groups and brands too; this amends the wording "Hide from her book" of VV-0356-POLICY-012 and VV-0359-POLICY-007, not their meaning (lead decision hide-from-this-book).
- [VV-0361-POLICY-018] Views of a book: a book view (Subject filter on) shows the items in the book that are neither hidden from this book nor hidden everywhere. The Hidden view with a Subject filter shows that book's items hidden from this book or hidden everywhere, each tile marked "Hidden from this book" or "Hidden everywhere", with "Show in this book again" or "Show again"; without a Subject filter the Hidden view lists the items hidden everywhere only, as before.
- [VV-0361-POLICY-019] Subjects tab: the Sourcebook page gains the tab "Subjects" after "Gallery" and keeps opening on Gallery. The tab holds one table (Name, Kind, Groups or Members, Sources, Items in book) with a filter field and "New subject…", an inline row with name, kind and Save; clicking a row opens that subject's page inside the tab with "← Subjects"; no modal and no card. This amends VV-0357-POLICY-001 (the page now shows the tabs Gallery and Subjects; New and Calendar still appear with their packets) (lead decision ui).
- [VV-0361-POLICY-020] The subject page shows, top to bottom in one scroller: the name line ("Summer · person · born 2004 · also known as 써머, Lee Eunseo, 이은서") with "Edit"; the names editor (each name with its "Use to find her in titles" switch, "Add name", "Remove", and "Move up" to make a name the display name; the kind and the begin date); for a person "Member of: ODD YOUTH ×" with "+ Add to a group…", for a group "Members: Summer × …" with "+ Add member…"; "Note"; the "Sources" table (Source, Service, Subscriptions, In book, Not downloaded yet, Last checked, the state "Linked" or "Not found in your subscriptions", "Everything from this source", "Unlink") with "Link a subscription…"; the book line ("1,204 items · 3 hidden from this book · 412 without upload date · Updated 2 min ago · Update now"); "Open book", which shows the Gallery with the Subject filter; "Delete…" and "Merge into…".
- [VV-0361-POLICY-021] Notes on subjects: the subject page shows the subject's note in the existing note editor (plain text, at most 20,000 characters, as VV-0359-POLICY-001), kept in the safety copy and restored like item notes; Find still reads item notes only (VV-0360-POLICY-013). This amends VV-0359-POLICY-001 ("Notes on subjects, events and sources arrive with their packets"): notes on subjects arrive here, notes on events and sources still with their packets.
- [VV-0361-POLICY-022] "Link a subscription…" opens a drawer at the right edge inside the Sourcebook frame, never past it, with its height capped so every row and "Link N" are reachable at the hidden 800×600 window: a filter field, the service buttons All, YouTube, Instagram, TikTok and Image, one row per profile link (label, profile link, "subscribed twice" where it applies, items, and "Linked" or a check box) and "Link N" at the bottom. It lists at most 2,000 profile links; the filter narrows them. Linking shows "Linked 3 sources. Updating this book…" on the status line.
- [VV-0361-POLICY-023] Subject filter: the gallery toolbar gains "Subject ▾", a popover like "Tag ▾" with a filter field that lists subjects, persons and groups, with their item counts; choosing one shows that subject's book, one subject at a time, and the filter line reads "Subject: Summer ×". The Subject filter combines with All, Pictures, Videos, Favourites, Hidden, the tag and album filters and Find: with an album filter on the album's order wins, with Find text the Find order wins, otherwise the book order (upload date, newest first) holds. The count shows "N items" or "N+ items" (VV-0359-POLICY-014). This delivers the person filter of VV-0356-POLICY-009 for every kind of subject (lead decision gallery-filters).
- [VV-0361-POLICY-024] "Everything from this source", in the subject page's Sources table and in the viewer's From row, filters the gallery to that source's items ("Source: ODD_YOUTH shorts ×" on the filter line), combined with the kind buttons, Favourites, Hidden, the tag and album filters and Find, for at most 20,000 items. This delivers the "Everything from this source" of plan Appendix A.
- [VV-0361-POLICY-025] Book actions on many items: the selection bar gains "Add to book…" and, with a Subject filter on, "Hide from this book". A selection (up to 2,000 picked items) or the current view (walked to its end, never only the tiles on screen, VV-SOT-004; more than 20,000 items refused before anything is written) runs as the tag runs do (VV-0360-POLICY-009): confirm, progress with Cancel, a report and Undo in this session. Adding puts an item in the book; removing an item the operator added takes it out unless a source still brings it (counted "still from a source"); hiding and showing set "Hide from this book" (lead decision bulk-book).
- [VV-0361-POLICY-026] Viewer: the facts block gains "Who: Summer · ODD YOUTH" as chips whose tooltip and accessible name give the reason ("from her source", "named in a group video", "added by you"; "×" on an added chip removes the add, with Undo), "+ Add to a book…" (a field listing subjects), "From: <the source's label> (YouTube) · Everything from this source" (the sources of the item's book rows, else the item's subscription titles) and "Uploaded 2025-11-30" or "Downloaded 2026-03-07 (upload date unknown)". With a Subject filter on, the actions row gains "Hide from this book" or "Show in this book again". The facts block keeps its height limit and its own scroll, so the picture keeps at least 183 px at the hidden 800×600 window (WP-0360 defect D1). This delivers "who" of VV-0356-POLICY-008 in the viewer.
- [VV-0361-POLICY-027] Tiles: with Captions on, the caption shows up to two subject names and "+N" for the rest before the tags; with a Subject filter on, its date is the book date with "up" or "dl" (VV-0361-POLICY-015). This delivers "who" of the caption line of VV-0356-POLICY-008.
- [VV-0361-POLICY-028] Rename, merge, delete and Undo: a rename and every change of names, kind, date, members, links or a book is one save with Undo on the status line, undone by saving the previous value as a new save (VV-0356-POLICY-011). "Delete…" asks one inline confirmation ("Delete Summer? Her book, links and notes are kept and come back with Undo.") and then marks the subject deleted: it leaves every list, filter, count and update while its links, members, book and note are kept, and Undo makes it active again. "Merge into…" takes a subject of the same kind only: the merged subject's names are added to the target's (duplicates dropped, at most 32), its sources and member links move to the target, the items the operator added to or hid from its book move with those marks, it is marked merged, and the target's book updates; Undo of a merge restores both subjects. A merge across kinds or past a limit is refused with a plain sentence before anything is written. Undo is offered in this session only, not after a restart (open decision 3, settled with its default; lead decision retire-and-undo).
- [VV-0361-POLICY-029] Book updates and subject delete and merge join the runs of VV-0360-POLICY-010, one at a time: starting another answers that one is already running and names it, and an update due because a book opened waits for the next opening. This amends VV-0360-POLICY-010.
- [VV-0361-POLICY-030] The operator's subscriptions stay read-only to Sourcebook: it never creates, changes, pauses or deletes a subscription, membership, archiver or library row; linking, updating, unlinking, member changes, merge, delete, restore and a rollback leave the subscription and archiver records byte-identical, which this packet proves; a URL the operator already subscribes to is linked, never subscribed again (CLAUDE.md user data preservation; VV-0356-POLICY-035; plan "every packet").
- [VV-0361-POLICY-031] Nothing in this packet deletes: unlinking detaches a link, a member leaves by a detached link, an item leaves a book with its record kept, and deleting a subject marks it deleted. Deleting a subject deletes no picture, video, library row, subscription or file. This amends VV-0364-POLICY-029 and VV-0360-POLICY-020 with these cases (lead decision standing-rule).
- [VV-0361-POLICY-032] Subject names, source labels, profile links, titles and dates live only in records: no file or folder Sourcebook names carries one (VV-0364-POLICY-022, O3).
- [VV-0361-POLICY-033] Safety copy: before each save it records subjects (names with their switches, kind and begin date, active, deleted or merged), members, sources and subscription links by service and profile link (not by subscription id), which item is in which book and why, "Hide from this book" and subject notes, as VV-0356-POLICY-036 and VV-0359-POLICY-008 require; "Check now" (VV-0364-POLICY-015) and the start-up repair cover them. Upload dates are not in the safety copy: they are the archiver's facts, read again at every update.
- [VV-0361-POLICY-034] Restore brings back subjects, members, sources and links, book membership, "Hide from this book" and subject notes. A subject of the safety copy is found in this profile by the same subject, else by exactly one active subject of the same kind and display name (this profile's own names are kept), else it is made; two or more candidates also make a new subject and are counted "ambiguous". Sources are found by profile link, so links work in a fresh profile whose subscriptions have other ids. The fill rule of VV-0364-POLICY-006 holds. After a restore that wrote anything, the restored books update from this profile's own subscriptions; a source whose subscription this profile lacks shows "Not found in your subscriptions"; restore never creates, changes or deletes a subscription (VV-0364-POLICY-010). The report gains the rows "Subjects", "Members and sources" and "Books". This amends VV-0364-POLICY-004 (subjects, sources and links now join the restore), VV-0364-POLICY-011 and VV-0360-POLICY-016 (the report rows) (lead decision restore).
- [VV-0361-POLICY-035] Gate G3 reruns for every kind the safety copy holds: Note (on items and on subjects), Hidden, Scrape id, Removed, tag and album names, tag and album state, tagged items, album positions and the eight new kinds (subject names, subject kind and date, subject state, members, source definitions, source links, book membership and "Hide from this book"), with VV-0364-POLICY-025's conditions plus sources found by profile link where the subscription ids differ and subscription rows unchanged. This amends VV-0364-POLICY-025 and VV-0360-POLICY-017 (the kind lists).
- [VV-0361-POLICY-036] `vv` reads the new kinds: `vv rebuild` writes subjects, members, sources and links and each item's books, `vv show` prints an item's books, and `vv verify` counts the new kinds and the lines it does not understand (VV-0364-POLICY-024, VV-0360-POLICY-019).
- [VV-0361-POLICY-037] Lines of later packets: from this packet on, a safety-copy line of a kind this build does not know is skipped and counted by the start-up repair, "Check now", restore and `vv` instead of making the safety copy unreadable, so a rollback to this build after a later packet reports some lines not understood. The WP-0360 build does not have this: started on a profile of this packet it may switch saves off with one plain sentence, and it never fails to start (VV-0359-POLICY-009; lead decisions journal-kinds, rollback-check).
- [VV-0361-POLICY-038] "Send to Facial…" takes the current view with its Subject or source filter; the Hidden view and more than 20,000 pictures are refused as before. This amends VV-0360-POLICY-018.
- [VV-0361-POLICY-039] Agents use the commands `/agent/capabilities` lists under `sourcebook_commands`: `sourcebook.subjects.list`, `sourcebook.subject.get` and `sourcebook.subscriptions.list` (read) and `sourcebook.subject.define`, `sourcebook.subject.retire`, `sourcebook.member.set`, `sourcebook.source.link`, `sourcebook.book.sync` and `sourcebook.book.set` (write, each with an `operation_id`); `sourcebook.bulk.apply` gains the book actions, `sourcebook.note.set` takes a subject, and the gallery and Facial commands take the Subject and source filters; writes follow the live-action switch; seats still reach no command (VV-0358-POLICY-007). Every new control declares the agent action contract (VV-0357-POLICY-021) and no new control is a card. This amends VV-0360-POLICY-022 (the command list).
- [VV-0361-POLICY-040] The built-in manual gains the plain-text topic "Subjects and their books" directly after "Tags and albums" ("Safety copy and Facial folder" stays the last topic): what a subject is (person, group, brand, other); names and the "Use to find her in titles" switch, and how names match (whole words in Latin script, anywhere in Hangul and other scripts written without spaces); members; linking existing YouTube, Instagram, TikTok and image subscriptions (nothing is downloaded, changed or deleted; the archiver keeps fetching as before; the same channel subscribed twice counts once); which items enter a book (her sources; a group's items only when the title names her; items the operator adds); that VoxVulgi keeps no descriptions, so only titles count; that Instagram stories are not told apart yet; "Hide from this book" versus "Hide everywhere"; upload date versus download date; "Update now"; "Not found in your subscriptions"; unlink; rename, merge, delete and Undo in this session; that subjects and books are in the safety copy and come back with a restore; that no age is computed and nothing is filtered by age; the agent commands with `operation_id`. The Sourcebook "?" help gains one sentence on Subjects and the Subject filter. `/agent/manual` and Options > User manual show it. This amends VV-0360-POLICY-023 ("Tags and albums" is no longer the topic just before "Safety copy and Facial folder") (lead decision manual).
- [VV-0361-POLICY-041] Starting VoxVulgi: the subject tables and indexes are defined in the database-ready step after the tag indexes, also in Safe Mode; subjects read and save in Safe Mode, "Update now" runs there and no update starts there because a book opened; a start of this build is on average at most 2 seconds slower than a start of the WP-0360 build (VV-STARTUP-001 to VV-STARTUP-004).
- [VV-0361-POLICY-042] Start values (open decision 4, settled with its default): 1,000 active subjects, 32 names of at most 64 characters, 50 members per group, 64 sources per subject, 50,000 items per book, 2,000 profile links in the link list, runs in chunks of 200 items. The first update of a subject linked to 13 sources with 5,966 member rows (the spike-2 shape) ends within 60 seconds, an update with nothing new within 3 seconds, and a book page of 200 items at 20,000 book items answers in a median of at most 150 ms.
- [VV-0361-POLICY-043] Not in this packet: events, the calendar, placement on events by upload date, "By date" marks and the 456 unconfirmed events (packet 6, WP-0362); colours and walks (packets 7 and 12) and a refresh counting as a walk; agent proposals of subjects, names or sources (packet 15); public sites as sources and owner-marked image sources (packet 12); dates read from titles (spike 8 counts them for packet 6); face recognition or any check of who is in a picture (VV-0356-POLICY-042); membership dates, former members and sub-units; subjects on the Media Library, Instagram or TikTok pages (plan Milestone 3 A); any download, refresh or fetch; Undo after a restart; any age computed from a begin date. No rule in `CLAUDE.md`, `AGENTS.md`, `build_rules.md` or `PROJECT_CODEX.md` changes in this packet (lead decision no-authority-text, open decision 7).
- [VV-0361-POLICY-044] Spike 8 result (lead decision D-2026-12-04-wp0361-spike8; `wp_runs/WP-0361/spike_08/summary.md`): measured on a read-only copy of VoxVulgi's database taken while VoxVulgi was closed (the live listings identical before, after the copy and after the run; the copy is kept until the operator decides), 578 of the 2,629 downloaded items of the 13 YouTube subscriptions carry an upload date (22.0 %, all from the provider's metadata), so the 95 % bar fails and the fail branch holds: most items in a book sit at their download date and show "Downloaded … (upload date unknown)" (VV-0361-POLICY-015). Reads stay under 300 ms per 1,000 members only when the metadata is read by its record key. 1,035 of the 2,051 undated items carry a date in their title; packet 6 decides whether title dates count and which time zone applies, and places items by upload date. This amends VV-0361-POLICY-016 (spike 8 is measured, no longer pending) and VV-0361-POLICY-042 (the live shape is 5,164 member rows, 3,417 distinct items and three duplicate channel pairs, not 5,966 rows and two pairs).
- [VV-0361-POLICY-045] Lead decision D-2026-12-04-wp0361-s0-gaps settles the S0 gaps: (a) wording is kind-neutral: the name switch reads "Use this name to find titles"; the Who reason reads "from its own source" or "from a group source, named in the title"; deleting asks "Delete <name>? Its book goes; its items stay in the library and in other books."; (b) the begin date of kind other is labelled "Since"; (c) the selection bar also offers "Show in this book" (book_show) and "Remove from this book" (book_remove_added, only for items added by hand); (d) in the Hidden-in-this-book view the marks sit on the tiles and "Show in this book again" / "Show again" sit in the viewer; (e) Subject ▾ lists every kind, grouped Person, Group, Brand, Other; it sits before Tag ▾; (f) "Everything from this source" sorts like a book: newest upload date first, download date where the upload date is unknown; (g) the viewer's date row replaces the old Downloaded row and keeps the existing date format ("4 Dec 2026"): "Uploaded 4 Dec 2026" or "Downloaded 4 Dec 2026 (upload date unknown)"; (h) the filter line shows the disambiguated name, e.g. "Subject: Summer (ODD YOUTH) ×"; (i) book run lines read word for word: "Added <n> items to the book of <name>; <m> were in it already.", "Removed <n> items from the book of <name>.", "Hidden <n> items in the book of <name>.", "Shown <n> items in the book of <name> again." (1 item singular); (j) Update now is disabled while an update runs, and the update status shares the filter line to save a row at 800x600.

## Sourcebook tags, albums and Find (WP-0360)

Packet 4 of Sourcebook (VV-0356-POLICY-001 onward). Operator 2026-12-03: "All defaults" (plan decision O1) and "Name, date, location and other meta data should be held by vv, and shown in the gallery, together with its notes and tags." (O5). Plan: `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md` delivery table row 4 ("Tags, albums, tag index") and gate G3. Contract: `governance/workflow/work_packets/WP-0360_SOURCEBOOK_TAGS_ALBUMS_v1.json` (decisions `D-2026-12-03-wp0360-*`, all confirmed by the lead in `D-2026-12-04-wp0360-lead-confirm`, which also settles operator questions 1 and 2 with their defaults; its `interface` block holds the exact values); refinement: `WP-0360_SOURCEBOOK_TAGS_ALBUMS_v1_REFINEMENT.md`. Design: `TECHNICAL_DESIGN.md` VV-0360-TD-001 onward. Mock-up (a guide for the frontend, not an operator gate): `governance/mockups/WP-0360/tags_and_albums.html`. Screen words are those of plan Appendix A ("Tag", "Album", "Note", "Favourite", "Hidden", "Picture", "Video", "Safety copy"). Where a rule below amends an older rule it names that rule; the older text stays as written.

- [VV-0360-POLICY-001] A tag is a plain name the operator puts on any library item shown in Sourcebook, picture or video. An item carries at most 64 tags and a library holds at most 5,000 tags (start values). Tags have no colour (colour in Sourcebook already means event depth), no hierarchy, no parents, siblings or aliases; a name may contain ": " as plain text, as in "outfit: red gown" (lead decision tag-model).
- [VV-0360-POLICY-002] An album is a named set of items with the operator's own order (operator question 2, settled with its default by the lead). An item can be in many albums; a library holds at most 1,000 albums and an album at most 20,000 items (start values). A tag and an album may have the same name (lead decision albums).
- [VV-0360-POLICY-003] Tag and album names: the typed text is stored in its composed Unicode form, trimmed, with every run of white space made one space; a name is 1 to 64 characters and is refused with one plain sentence when it is empty, longer, or holds a control character, a line or paragraph separator or the replacement character U+FFFD. Names match ignoring letter case and ignoring composed or decomposed form, so a Hangul name typed either way is one tag; fullwidth letters, circled digits and fractions stay apart from their ordinary forms, "ß" and "SS" stay apart and Turkish dotted I follows the default rule; the manual says so. At most one active tag and one active album hold a name (a deleted or merged one keeps its name for history only); creating a name that is held gives the existing one (lead decision tag-names).
- [VV-0360-POLICY-004] The viewer's facts block gains a "Tags" row with chips ("red gown ×") and "+ Add tag", a field that lists existing tags as you type, where Enter on a new name makes the tag, and an "Albums" row with chips and "+ Add to album". Removing a chip shows "Removed red gown. Undo". This delivers the tags of VV-0356-POLICY-008 in the viewer and the tags VV-0357-POLICY-010 left to later packets.
- [VV-0360-POLICY-005] Album order: new members go to the end in the order they were added, and a view added as a whole keeps the view's order. The album view lists its members in the album's order; while an album filter is on, the viewer's actions row shows "Move: Start · Earlier · Later · End", and Undo of a move puts the item back exactly where it was. Slideshow over an album plays in the album's order, because it follows the view order (VV-0357-POLICY-012).
- [VV-0360-POLICY-006] Tiles: with Captions on, the caption line shows up to two tag names and "+N" for the rest; the tile's accessible name lists its tags; with Captions off no tag chips render (VV-0357-POLICY-007). Albums are not shown on tiles.
- [VV-0360-POLICY-007] Gallery filters: the toolbar gains, after the kind buttons and Find, "Tag ▾", "Album ▾" and "Select". "Tag ▾" opens a list with a filter field showing tags by name with their item counts; choosing one adds a tag filter (at most 4; an item must carry all of them); its footer holds "Tag this view…" and "Manage tags…". "Album ▾" lists albums the same way, filters by one album, and its footer holds "New album…", "Add this view to album…" and "Manage albums…". Tag and album filters combine with All, Pictures, Videos, Favourites, Hidden and Find. While any filter is on, one line under the toolbar reads "Showing: Tag: red gown × · Tag: stage × · Album: best ×" with "Clear filters"; with no filter there is no line. The count shows "N items" or "N+ items" as VV-0359-POLICY-014. This delivers the tag and album filters of VV-0356-POLICY-009 and amends VV-0357-POLICY-002 (no tag or album filter, no selection bar and no tag control in packet 1).
- [VV-0360-POLICY-008] Select: "Select" turns on picking; a tile click or Space toggles its pick (a check mark on the tile), at most 2,000 picked items. While anything is picked, the selection bar replaces the filter line: "N selected | Tag… | Remove tag… | Add to album… | Remove from album… | Hide everywhere | Clear". "Hide everywhere" hides the picked items as the viewer's "Hide everywhere" does (VV-0359-POLICY-005).
- [VV-0360-POLICY-009] Tagging many items is a background run shown on one status line under the toolbar, as "Send to Facial…" (VV-0364-POLICY-020): first "Tag the N items of this view with red gown?" with "Confirm" and "Cancel"; then "Tagging i of N… Cancel"; then "Tagged N items with red gown (M already had it). Undo". The same line serves untagging, adding to and removing from an album, delete and merge. "This view" means every item of the current view with its filters to its end, never only the tiles on screen (VV-SOT-004); a view with more than 20,000 items is refused before anything is written with "This view has more than 20,000 items; narrow it with Find, a tag or a kind". Cancel keeps what was already written. The window, the viewer and the agent bridge stay live during a run.
- [VV-0360-POLICY-010] One run at a time among restore, preview, Facial folder, tagging many items, Undo of such a run, tag or album delete or merge, and album reordering; starting another answers that one is already running and names it. This amends VV-0364-POLICY-012.
- [VV-0360-POLICY-011] Every tag and album change has Undo (VV-0356-POLICY-011). A single change (a chip added or removed, an album move, a rename) is undone by saving the previous value as a new save, as notes and hide (VV-0359-POLICY-002, VV-0359-POLICY-005). Undo of a run writes back only where an item still holds what the run wrote; later changes are kept and counted "changed since"; a deleted or merged tag or album becomes active again. Undo is offered in this session only, for the last 20 runs; after a restart it is not offered, and the manual says so (open decision 3 default).
- [VV-0360-POLICY-012] "Manage tags…" and "Manage albums…" open a drawer at the right edge with a table (Name, Items, Rename, Merge into…, Delete); no card. Rename is inline and applies to every item at once; renaming to a name another tag of the kind holds is refused with "A tag named X exists; merge into it instead" (for an album: "An album named X exists"). Merge goes into another tag of the same kind only: its items get the target and lose the source (an album's members are appended after the target's members in the source's order). Delete asks one inline confirmation, "Remove the tag X from N items?", removes it from every item and takes it out of the lists and filters. A tag or album with more than 20,000 items is refused with a plain sentence. Undo of a delete or merge brings it all back (lead decision tag-retire).
- [VV-0360-POLICY-013] Find now also matches the words of an item's note, with the same rule as the rest of Find (the typed text anywhere, ignoring case). Items found only by their note come after the other matches, newest first. Find still filters only the current view and never reads notes on subjects or events. The field keeps the label "Find" and its placeholder becomes "title, tag, note, source…". This delivers "Find in these pictures" over notes, tags and titles of VV-0356-POLICY-009 under the label "Find", amends VV-0357-POLICY-005's placeholder and delivers the Find over note words that VV-0359-POLICY-020 deferred to WP-0360 (lead decision find-notes).
- [VV-0360-POLICY-014] Because tags and albums live in VoxVulgi's existing tag tables, the Media Library search and the Jobs search also find items by tag and album names, with the match reason "tag" (operator question 1, settled with its default by the lead). A deleted or merged tag's name matches nothing. The Media Library page itself does not change (VV-0357-POLICY-023, VV-0359-POLICY-007); the manual says so (lead decision engine-effects).
- [VV-0360-POLICY-015] The safety copy records every tag and album change (names, delete and merge, which item carries which tag or belongs to which album, and album order) before it is saved, as VV-0359-POLICY-008 and VV-0356-POLICY-036 require; "Check now" (VV-0364-POLICY-015) and the start-up repair cover them.
- [VV-0360-POLICY-016] Restore brings back tags, albums, which items carry them and album order. A tag or album of the safety copy is found in this profile by the same tag, else by an active tag or album of the same kind and name (this profile's own name is kept), else it is made; a deleted or merged one is restored in that state. The fill rule of VV-0364-POLICY-006 holds for tagged items. The report gains the rows "Tags and albums" and "Tagged items". This amends VV-0364-POLICY-004 (tags and albums now join the restore) and VV-0364-POLICY-011 (the report rows).
- [VV-0360-POLICY-017] Gate G3 reruns for every kind the safety copy holds: Note, Hidden, Scrape id, Removed, tag and album names, tag and album state, tagged items and album positions, with VV-0364-POLICY-025's conditions plus equal album orders after restore and after a chain restore. This amends VV-0364-POLICY-025's kind list.
- [VV-0360-POLICY-018] "Send to Facial…" takes the current view with its tag and album filters; an album sent to Facial is a set and its order plays no part; the Hidden view and more than 20,000 pictures are refused as before. This amends VV-0364-POLICY-020 ("All, Pictures or Favourites, with its Find text").
- [VV-0360-POLICY-019] `vv` reads the new kinds: `vv rebuild` writes tags and albums and which items carry them, `vv show` prints an item's tags and albums, and `vv verify` counts the new kinds (VV-0364-POLICY-024).
- [VV-0360-POLICY-020] Nothing in this packet deletes: removing a tag or album from an item detaches it and keeps its record; deleting or merging a tag or album marks it and detaches its items. Deleting a tag or album deletes no picture, video, library row or file; the gallery still has no delete (VV-0356-POLICY-011). This amends VV-0364-POLICY-029 with these cases (lead decisions link-rows, standing-rule).
- [VV-0360-POLICY-021] Tag and album names live only in records: no file or folder Sourcebook names carries a tag or album name (VV-0364-POLICY-022, O3).
- [VV-0360-POLICY-022] Agents use the commands `/agent/capabilities` lists under `sourcebook_commands`: `sourcebook.tags.list` (read) and `sourcebook.tag.define`, `sourcebook.tags.set`, `sourcebook.tag.move`, `sourcebook.tag.retire`, `sourcebook.bulk.apply` and `sourcebook.bulk.undo` (write, each with an `operation_id`); the gallery and Facial commands take the tag and album filters; writes follow the live-action switch; seats still reach no command (VV-0358-POLICY-007). Every new control declares the agent action contract (VV-0357-POLICY-021) and no new control is a card. This amends VV-0364-POLICY-026's command list.
- [VV-0360-POLICY-023] The built-in manual gains the plain-text topic "Tags and albums" directly after "Notes and hide" ("Safety copy and Facial folder" stays the last topic): what a tag and an album are; adding and removing in the viewer; the Tag ▾ and Album ▾ filters and that filters combine; Select, the selection bar and "Tag this view…" (up to 2,000 picked or 20,000 in a view); Undo in this session only; rename, merge and delete; album order and Move; Slideshow in album order; Find over note words; how names match; tags and albums in the safety copy and restore; that the Media Library search finds tag and album names; the agent commands with `operation_id`. The Sourcebook "?" help gains one sentence on tags, albums and Find. `/agent/manual` and Options > User manual show it (lead decision manual).
- [VV-0360-POLICY-024] An agent snapshot of the Sourcebook page waits for the gallery's tiles to settle, at most 3.5 seconds, also when the window is captured natively, so a snapshot of the visible app shows pictures rather than grey boxes; the snapshot answer does not change (VV-0358-POLICY-012). This delivers VV-0357-POLICY-020 for the native capture, which VV-0358-TD-021 moved to this packet.
- [VV-0360-POLICY-025] Starting VoxVulgi: the tag indexes are built in the database-ready step, also in Safe Mode, in at most 2 seconds at 100,000 tagged-item links; tags and albums read and save in Safe Mode; a start of this build is on average at most 2 seconds slower than a start of the WP-0364 build (VV-STARTUP-001 to VV-STARTUP-004). A tag view's first 200 items are read in at most 150 ms at 100,000 links.
- [VV-0360-POLICY-026] Not in this packet: tag hierarchy, parents, siblings, aliases and colours; suggested or agent tags (packet 15); tags or albums on the Media Library, Instagram or TikTok pages (plan Milestone 3 A); keyword export to XMP or sidecar files; smart albums; subjects, events and books (packet 5 onward); Undo after a restart. No rule in `CLAUDE.md`, `AGENTS.md`, `build_rules.md` or `PROJECT_CODEX.md` changes in this packet (lead decision no-authority-text).
- [VV-0360-POLICY-027] Lead decision D-2026-12-04-wp0360-s0-gaps settles the S0 gaps: (a) "Hide everywhere" from the selection bar has the same session Undo as tag runs: it writes back the previous hidden value only where the row still holds the run's value. (b) Album ▾ holds one album: choosing a second album replaces the first. (c) Deleting an album asks "Delete the album <name>? Its <n> items stay in the library; only the album and its order go." (d) Tag ▾ and Album ▾ counts count available items only, the same set the views show. (e) A tile found only through its note shows "in note" after the pencil mark in its caption. (f) Status lines follow one pattern, tested word for word: "Added the tag <name> to <n> items.", "Removed the tag <name> from <n> items.", "Added <n> items to the album <name>.", "Removed <n> items from the album <name>.", "Renamed <old> to <new>.", "Merged <name> into <target>: <n> items.", "Deleted the tag <name>.", "Deleted the album <name>.", "Moved to the start of <album>.", "Moved earlier in <album>.", "Moved later in <album>.", "Moved to the end of <album>." (g) Rename has Undo in this session.

## Sourcebook restore, standalone rebuild and Facial folder (WP-0364)

Packet 8 of Sourcebook (VV-0356-POLICY-001 onward). Operator 2026-12-03: "All defaults" (plan decision O1), "no names event dates or locations in name, just a scrape id" (O3) and "there is no facial training hand off. i manually select images facial just pre filters the rubish." (O4). Plan: `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md` delivery table row 8 and gate G3. Contract: `governance/workflow/work_packets/WP-0364_SOURCEBOOK_RESTORE_REBUILD_FACIAL_v1.json` (decisions `D-2026-12-03-wp0364-*`, all confirmed by the lead in `D-2026-12-03-wp0364-lead-confirm`; its `interface` block holds the exact values); refinement: `WP-0364_SOURCEBOOK_RESTORE_REBUILD_FACIAL_v1_REFINEMENT.md`. Design: `TECHNICAL_DESIGN.md` VV-0364-TD-001 onward. Mock-up (a guide for the frontend, not an operator gate): `governance/mockups/WP-0364/safety_copy_and_facial.html`. Where a rule below amends an older rule it names that rule; the older text stays as written.

- [VV-0364-POLICY-001] Restore is operator-started from Options > Diagnostics > "Sourcebook safety copy" > "Restore from a safety copy…", an inline disclosure in that section (no modal, no card): "Choose folder…" picks the safety copy to restore from (a primary, a mirror or any copy holding `sbj_<8 digits>.jsonl` files), "Pictures folder…" optionally picks a folder of pictures, "More" shows up to 8 path changes (from, to) for a library that moved to another drive or share, then "Preview" and "Restore". A restore can be run again at any time; a second run from the same copy changes nothing (lead decisions restore-run, restore-fill, ui).
- [VV-0364-POLICY-002] "Preview" comes before "Restore" in the panel: it reads the chosen copy and reports what a restore would write, and writes nothing (no record, no safety-copy line, no file).
- [VV-0364-POLICY-003] Restore refuses, with one plain sentence, this profile's own safety-copy folder or mirror, a folder without safety-copy files, more than 8 path changes and a copy larger than 4 GiB; an isolated profile refuses a safety-copy or pictures folder outside the profile. Restore only reads the chosen folder: it never creates, renames, changes or deletes anything in it (lead decision restore-source).
- [VV-0364-POLICY-004] In this packet restore brings back every kind the safety copy holds now: Note, Hidden (hide everywhere), a picture's scrape id and removed. Tags, albums, subjects, events, sources and the other kinds of VV-0356-POLICY-036 join the restore with their packets, which extend it and rerun the drill of VV-0364-POLICY-025.
- [VV-0364-POLICY-005] Restore finds each item of the copy in this library by the first of: the same library item, the same scrape id, the same source service and media id, the same file path (after the path changes, and ignoring the difference between `\\?\` and ordinary paths, slash direction and letter case). Items it cannot find are counted "Not found", and the first 50 are listed by their keys, never with note text (lead decisions identity-ladder, path-normalisation).
- [VV-0364-POLICY-006] Restore never overwrites what this profile already has: a value this profile lacks is restored; the same value is counted "Already there"; another value is "Kept" and left as it is. A save made in this profile while a restore runs is never lost (lead decision restore-fill).
- [VV-0364-POLICY-007] A damaged safety copy stops the restore at the first damaged line (a changed byte, a missing save number, a missing file number, a swapped or duplicated line); a damaged line is never skipped. Preview names the file, line and save number, and "Restore" then writes nothing; restoring only the saves before the damage is an explicit request (`allow_partial`) whose report names the last save used. An unfinished last line left by a crash is not damage (lead decision restore-damage).
- [VV-0364-POLICY-008] Restored values are saved as ordinary saves of this profile and recorded in this profile's own safety copy with the actor "restore", so this profile's safety copy can itself restore it later; the old history is not copied (lead decision restore-journaling).
- [VV-0364-POLICY-009] With a pictures folder, restore adds a picture to the library only for an item that was not found, has a scrape id in the copy and is not removed, and only when the pictures folder holds `<scrape id>.<type>` (flat or inside its `<3 hex>` folder) with exactly those bytes; a file whose bytes differ from its name is counted and left untouched. A removed picture never comes back (lead decision registration).
- [VV-0364-POLICY-010] Restore changes only Sourcebook's own records and, for pictures it adds, the library item and finished import job the existing local import writes; it never creates, changes or deletes a subscription (YouTube, Instagram, TikTok or image), another job or another library row, and it deletes nothing.
- [VV-0364-POLICY-011] While a restore runs the panel shows one progress line with "Cancel"; cancelling keeps what was already written, and a later run completes the rest. The report is a table with one row per kind (Note, Hidden, Scrape id, Removed) and the columns "In the safety copy", "Restored", "Already there", "Kept" and "Not found", followed by one line with pictures added, files missing and files that did not match their name. Restore runs in the background: the window, the viewer's "Saved" and the agent bridge stay live during it.
- [VV-0364-POLICY-012] One restore, preview or Facial run runs at a time; starting another answers that one is already running and names it.
- [VV-0364-POLICY-013] A safety copy belongs to one library. When this profile finds that its safety copy belongs to another library (for example the database was lost but the folder setting survived), it changes nothing in that copy, switches Sourcebook saves off and shows, in Options, where a save is attempted and in `sourcebook.journal.status`: "This safety copy belongs to another library. Restore from it, or start a new safety copy (Options > Diagnostics > Sourcebook safety copy)." A safety copy written before this packet is taken over by this library when the library already has Sourcebook records or the copy holds no saves (lead decision store-binding). This amends VV-0359-POLICY-009, which named only an unavailable folder and an unfinished repair as reasons for saves being off.
- [VV-0364-POLICY-014] "Start new safety copy…" is shown only while the safety copy belongs to another library or is unavailable. The chosen folder must be empty or new; the new safety copy starts empty and belongs to this library; the old folder and the old mirror are left as they are, and when the old mirror holds the other library's copy the new mirror goes to the next free `safety_copy_mirror_<n>` folder in app data (lead decision start-new).
- [VV-0364-POLICY-015] "Check now" compares the safety copy with Sourcebook's records, read-only, and shows one line: "Safety copy matches the records: N facts" or "N differences" with the first ones.
- [VV-0364-POLICY-016] Removed: an item counts as removed when it was deleted in VoxVulgi (its library row is gone, or its file is marked deleted by the operator); a missing file (an unplugged disk or NAS) and a pending delete do not count, and a removed item that becomes available again (undo or a new download) counts as present again. Only Sourcebook's own items (with a Sourcebook record or note) are checked: once a day while VoxVulgi is open (the first run 10 minutes after start, not in Safe Mode, never during a restore) and briefly at closing. Removed items are recorded in the safety copy so a restore never brings them back. This amends VV-0359-POLICY-013 ("the item field `removed` exists and stays false") and delivers the removal check VV-0359-POLICY-020 deferred to WP-0364 (lead decision removal-check).
- [VV-0364-POLICY-017] A picture's scrape id is the full 64-character lowercase hex SHA-256 of its bytes, and its type comes from its bytes, not its file name (jpg, png, gif, webp, bmp, tif, else its own short extension, else bin), so one picture always has one name `<scrape id>.<type>` (VV-0356-POLICY-006; lead decisions hash, scrape-id). Videos get no scrape id in this packet. Pictures get their scrape id in bounded background runs (at most 2,000 files, 2 GiB or 10 minutes per run, start values) after the daily removal check.
- [VV-0364-POLICY-018] The "Sourcebook safety copy" section shows an "Upkeep" line, "Removed items last checked <time>. Pictures with a scrape id: N of M.", with "Run now", which starts the removal check and a picture run at once.
- [VV-0364-POLICY-019] The viewer's "Scrape id" row now shows the 64-character scrape id for every picture that has one, and none for a video. This amends VV-0357-POLICY-010 ("a Scrape id row only when the item has a scrape id, which no item has in packet 1").
- [VV-0364-POLICY-020] The gallery toolbar gains "Send to Facial…". It opens one status line under the toolbar: "Make a Facial folder with the N pictures of this view? Videos are left out." with "Make folder" and "Cancel"; then "Placing i of N…" with "Cancel"; then "Facial folder ready: N pictures (L linked, C copied)." with the folder path, "Open folder" and "Copy path". The pictures are every picture of the current view (All, Pictures or Favourites, with its Find text) to its end, not only the rows on screen; videos are left out and counted. The button is disabled in the Hidden view ("Hidden pictures are not sent to Facial"), and more than 20,000 pictures is refused with "Narrow the view with Find or Favourites" (lead decisions facial-input, ui).
- [VV-0364-POLICY-021] The Facial folder is `<Sourcebook data folder>/handoff/<folder scrape id>/` and holds one flat level of files named `<scrape id>.<type>`. The folder's scrape id comes from its set of pictures, so the same view sends to the same folder and sending it again adds nothing, while another set makes another folder (lead decision facial-folder-id). This amends VV-0356-POLICY-004 for the Facial folder: its files sit in the folder itself, not inside `<3 hex>` folders, because Facial reads one flat folder.
- [VV-0364-POLICY-022] The folder names `safety_copy`, `safety_copy_mirror`, `safety_copy_mirror_<n>` and `handoff` are fixed infrastructure names carrying no person, event, date, place, source or job; besides them every file and folder Sourcebook names is a scrape id (with its type, or `.json` for a Facial folder's list), a safety-copy number (`sbj_<8 digits>.jsonl`, `sbj_status.json`) or a `<3 hex>` folder. This clarifies VV-0356-POLICY-004, VV-0356-POLICY-005 and VV-0359-POLICY-012; there is still no readable copy (O3).
- [VV-0364-POLICY-023] A Facial folder file is a hard link to the library picture when both are on the same disk and a copy otherwise. Deleting a file in the Facial folder is safe and does not touch the library; editing a linked file in place edits the library picture, and the manual says so (Facial itself only copies; lead decision facial-placement, open decision 2). VoxVulgi never overwrites a file in the folder: a file of the same name with other bytes is reported and left as it is, and a picture that Facial or the operator removed from the folder is not put back by a later send. Next to the folder, `handoff/<folder scrape id>.json` lists the folder's scrape ids, written once. VoxVulgi does not read Facial's decisions back in this packet (VV-0356-POLICY-014).
- [VV-0364-POLICY-024] `vv` is a standalone tool for the safety copy with no database and no network: `vv verify <folder>` reports whether a safety copy is intact, `vv rebuild <folder> --out <folder>` writes its facts to one neutral file named by the hash of the copy's last line, and `vv show` prints one item's facts. It never writes into the safety copy and never replaces a file. In this packet it runs from the repo build and is not shipped in the installed app (lead decision vv, open decision 1).
- [VV-0364-POLICY-025] Gate G3 for the kinds that exist now (Note, Hidden, Scrape id, Removed): a fresh profile restored from another profile's safety copy has the same facts on the same items, no removed picture comes back, its own "Check now" matches, a second restore changes nothing, a partly filled profile keeps what it had, and a profile restored from that profile's own safety copy has the same facts again. The drill passes in this packet before the Facial folder counts as delivered (VV-0356-POLICY-037).
- [VV-0364-POLICY-026] Agents use the commands `/agent/capabilities` lists under `sourcebook_commands`: `sourcebook.restore.preview`, `sourcebook.restore.run`, `sourcebook.facial.preview`, `sourcebook.facial.make`, `sourcebook.removed.check`, `sourcebook.pictures.hash`, `sourcebook.run.status` and `sourcebook.run.cancel`, every write with an `operation_id`; writes follow the live-action switch; seats still reach no command (VV-0358-POLICY-007). "Choose folder…", "Pictures folder…", "Start new safety copy…" and "Open folder" are not agent actions: agents give folders through the commands' inputs, and "Open folder" starts an external program (as VV-0357-POLICY-011).
- [VV-0364-POLICY-027] The built-in manual gains the plain-text topic "Safety copy and Facial folder": what the safety copy holds and what it does not (library rows, subscriptions, jobs); Check now; Restore (preview first, never overwrites, repeatable, stops at damage, the other-library sentence and Start new safety copy); removed items; scrape ids; the Facial folder (the pictures of the current view, named by a scrape id, hard link or copy, editing a linked file edits the library picture, removed files are not put back); `vv` and how to run it; the agent commands with `operation_id`. The Sourcebook "?" help names "Send to Facial…". `/agent/manual` and Options > User manual show it.
- [VV-0364-POLICY-028] Starting VoxVulgi: the safety copy's library check runs inside the existing start step and its 2-second repair budget; Safe Mode runs no daily check or picture run, but restore still works; a start of this build is on average at most 2 seconds slower than a start of the WP-0359 build. Closing VoxVulgi stops a running restore or Facial run at its next chunk or file, runs the removal check for at most 500 ms (skipped while a save is busy or the safety copy belongs to another library) and then writes the closing checkpoint. This amends VV-0359-POLICY-017.
- [VV-0364-POLICY-029] Nothing in this packet deletes, with one exception: the Facial folder builder removes the temporary `.part` file it created itself in the same run. Restore and the removal check mark, never delete; proof profiles and copies are left in place for the lead. This amends VV-0359-POLICY-013 together with VV-0364-POLICY-016 (lead decision standing-rule).
- [VV-0364-POLICY-030] Not in this packet: a readable copy or any name carrying a person, event, date, place, source or job (O3); a training set (O4); reading Facial's decisions back (plan Milestone 3 C); the scrape-id picture store and bringing in job 0007 (packets 9 and 11); a "Removed" view in the gallery (removed items already leave it; open decision 5); any change to the Media Library page. This packet delivers the restore and removal check that VV-0359-POLICY-020 deferred to WP-0364. No rule in `CLAUDE.md`, `AGENTS.md`, `build_rules.md` or `PROJECT_CODEX.md` changes in this packet (lead decision no-authority-text).
- [VV-0364-POLICY-031] Amends VV-0364-POLICY-013 and the mock-up (lead decision D-2026-12-03-wp0364-s0-conflicts): the foreign sentence reads "This safety copy belongs to another library. Start a new safety copy; then you can restore from the old folder." A foreign safety copy is restored only after "Start new safety copy…", by choosing the old folder as the restore source. When a preview stops at damage, the restore form shows "Restore the part before the damage" (agent id `sb-safety-restore-partial`, reversible_state_change), which runs the restore with allow_partial and restores only the lines before the damage. Upkeep "Run now" is disabled while saves are off ("Off while saves are off") and while a restore runs.

## Sourcebook crates, safety copy and notes (WP-0359)

Packet 3 of Sourcebook (VV-0356-POLICY-001 onward). Operator 2026-12-03: "All defaults" (plan decision O1) and "Name, date, location and other meta data should be held by vv, and shown in the gallery, together with its notes and tags." (O5). Plan: `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md` delivery table row 3. Contract: `governance/workflow/work_packets/WP-0359_SOURCEBOOK_CRATES_JOURNAL_NOTES_v1.json` (lead decisions `D-2026-12-03-wp0359-*`; its `interface` block holds the exact values); refinement: `WP-0359_SOURCEBOOK_CRATES_JOURNAL_NOTES_v1_REFINEMENT.md`. Design: `TECHNICAL_DESIGN.md` VV-0359-TD-001 onward. Where a rule below amends an older rule it names that rule; the older text stays as written.

- [VV-0359-POLICY-001] Notes under the item: the viewer shows one note per library item under its facts block, plain text of at most 20,000 characters (line endings become one kind; a NUL character is refused; a longer note is refused with a plain message). A cleared note is kept as empty text, never deleted. Notes on subjects, events and sources arrive with their packets. This fulfils the item-note part of VV-0356-POLICY-008 and the notes that VV-0357-POLICY-002 and VV-0357-POLICY-010 left to later packets.
- [VV-0359-POLICY-002] A note saves 1,000 ms after the last keystroke, when the viewer moves to another item, when the viewer closes, when the field loses focus and with the Save button. The status line shows "Saving…" and then "Saved" only after the save's receipt arrives (VV-0356-POLICY-040). Undo, shown after a save in the same viewer session, saves the previous text as a new save.
- [VV-0359-POLICY-003] A note is never silently overwritten: when it changed elsewhere since the viewer read it (another window or an agent), the save is refused, the status shows "Changed elsewhere" with a Reload button, and the typed text stays in the field.
- [VV-0359-POLICY-004] A tile whose item has a note shows a pencil mark at the end of its caption line (read aloud as "Has a note"), and the tile tells agents it has a note also while captions are off; the mark appears after the first save without reloading the page.
- [VV-0359-POLICY-005] "Hide everywhere" in the viewer hides the item from every Sourcebook view: the gallery kinds All, Pictures, Videos and Favourites now, and books and calendar rows when they arrive (packet 5 onward). It asks no confirmation; the status shows "Hidden everywhere. Undo", and Undo right after or "Show again" in the Hidden view brings the item back. Hiding deletes nothing (VV-0356-POLICY-011, VV-0356-POLICY-012).
- [VV-0359-POLICY-006] The gallery gains the kind button "Hidden" after Favourites; it lists only hidden items, newest first, and its viewer shows "Show again" where the other views show "Hide everywhere". This amends VV-0357-POLICY-002 (no Hidden filter and no hide control in packet 1) and VV-0357-POLICY-004 (kind buttons All, Pictures, Videos and Favourites).
- [VV-0359-POLICY-007] "Everywhere" means every Sourcebook view. The Media Library page stays unchanged in this packet (VV-0356-POLICY-043, VV-0357-POLICY-023), so a hidden item still shows there until plan Milestone 3 A moves the Media Library onto the gallery; the viewer help and the manual topic say so in one sentence (lead decision hide-scope). "Hide from her book" is a separate action that arrives with books (WP-0361; VV-0356-POLICY-012).
- [VV-0359-POLICY-008] The safety copy (the journal) records every Sourcebook save of this packet: note text, hidden everywhere and an item's content hash. A save is written to the safety copy before the store commits it; when the safety copy cannot be written the save fails with a plain message and nothing is saved, so "Saved" never shows for a save the safety copy lacks (VV-0356-POLICY-036, VV-0356-POLICY-040). The other kinds VV-0356-POLICY-036 lists join with their packets; restore is WP-0364 (packet 8).
- [VV-0359-POLICY-009] An unavailable safety-copy folder or an unfinished safety-copy repair never stops VoxVulgi from starting: Sourcebook saves are switched off with one plain sentence naming the reason and what to do (for example "Safety copy needs repair; restart VoxVulgi"), shown where a save is attempted, in Options and in `sourcebook.journal.status`; the rest of VoxVulgi works as before.
- [VV-0359-POLICY-010] The safety copy is kept twice: the primary in the Sourcebook data folder and a mirror in app data. The Sourcebook data folder is a setting in Options > Diagnostics next to the tile cache folder (setting `diagnostics.sourcebook-data-root`) with a status line, "Move folder…" and "Use default folder". Its default is `<app data>/sourcebook_data` until the operator picks a folder; while primary and mirror sit on one volume, Options and `sourcebook.journal.status` say so in one plain sentence. This amends VV-0356-POLICY-041 ("the safety copy live[s] on the data disk") for the default only: the safety copy reaches the data disk when the operator moves the folder there.
- [VV-0359-POLICY-011] "Move folder…" copies every safety-copy file to the new folder, checks each copy, switches to it and leaves the old folder as it is; it never deletes or moves the old files. An isolated profile refuses a folder outside the profile.
- [VV-0359-POLICY-012] Safety-copy files are named only by number (`sbj_00000001.jsonl`) plus one status file `sbj_status.json`; no person, event, date, place, source or job appears in any safety-copy file or folder name (VV-0356-POLICY-005).
- [VV-0359-POLICY-013] Nothing in this packet deletes: a note is cleared to empty text, a hide is undone by "Show again", a folder move leaves the old folder, the item field `removed` exists and stays false, and the gallery still has no delete (VV-0356-POLICY-011). Proof profiles, live-store copies and synthetic stores made for this packet's proofs are left in place and listed for the lead, who removes them only with the operator's permission (operator standing rule; lead decisions standing-rule and leave-copies).
- [VV-0359-POLICY-014] The gallery's first screen of All, Pictures and Videos each appears within 2 seconds on the operator's full library (163,108 items at WP-0357 P16), measured on a copy of the live store; this is WP-0357's A27, carried here as WP-0359 A26 (WP-0357 lead decision a27-moved). The total arrives after the first screen: the count line shows "N items" once the exact total is known and "N+ items" while it is not. This amends VV-0357-POLICY-006 ("shows the new total as N items"): a change of kind or Find text still returns the grid to the top, and the total may follow the rows.
- [VV-0359-POLICY-015] What "All" shows is unchanged by this packet: the pictures-and-videos-only "All" that VV-0357-POLICY-004 expected with packet 3 is not part of the WP-0359 contract, so VV-0357-POLICY-004's packet-1 content stays until a later packet decides it.
- [VV-0359-POLICY-016] Sourcebook's tables are prepared during start, in the database-ready step before the agent bridge and job runners, also in Safe Mode; notes and hide work in Safe Mode. A failure to prepare them ends the start with "Sourcebook schema failed: <reason>" through the existing database start error (VV-STARTUP-001 to VV-STARTUP-004). A start of this build is on average at most 2 seconds slower than a start of the WP-0358 build.
- [VV-0359-POLICY-017] Closing VoxVulgi waits at most 2 seconds for a Sourcebook save in flight, brings the mirror up to date and marks the safety copy's end with a checkpoint before the store stops (VV-DBRUNTIME-005).
- [VV-0359-POLICY-018] Agents read and write notes and hide through `/agent/command` with the commands listed in `/agent/capabilities` under `sourcebook_commands` (`sourcebook.note.set` and `sourcebook.item.hidden.set`, each with an `operation_id`); a write follows the live-action switch like every bridge write, and a retry with the same `operation_id` and the same input does not save twice. Seats still reach no command (VV-0358-POLICY-007). The proof command that holds a lock for up to 60 s exists only on isolated `--agent-headless` profiles and never on the operator's app.
- [VV-0359-POLICY-019] The built-in manual gains the plain-text topic "Notes and hide": writing a note, "Saved", "Changed elsewhere", Undo, "Hide everywhere", the Hidden view, "Show again", that the Media Library still shows hidden items, the safety copy and its folder setting, and the agent commands with `operation_id`; the Sourcebook "?" help mentions notes and "Hide everywhere". `/agent/manual` and Options > User manual show it.
- [VV-0359-POLICY-020] Deferred by the lead (lead decision deferrals): Find over note words moves to WP-0360 together with tags, so VV-0356-POLICY-009 ("Find in these pictures" over notes, tags and titles) and VV-0357-POLICY-005 ("Find") stay as written until then; the daily check that marks an item removed moves to WP-0364; tags and albums are WP-0360; subjects, books and "Hide from her book" are WP-0361; restore is WP-0364. No rule in `CLAUDE.md`, `AGENTS.md`, `build_rules.md` or `PROJECT_CODEX.md` changes in this packet (lead decision no-authority-text).
- [VV-0359-POLICY-021] The gallery kind "All" shows pictures and videos only; audio, subtitle and other files are left out, using the same media-kind rule as Pictures and Videos, so the All count equals Pictures plus Videos. This amends VV-0359-POLICY-015 and fulfils VV-0357-POLICY-004 (lead decision D-2026-12-03-wp0359-all-kind, 2026-12-03).

## Bridge hardening (WP-0358)

Packet 2 of Sourcebook (VV-0356-POLICY-001 onward). Operator 2026-12-03: "All defaults" (plan decision O1). Plan: `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md` topic `bridge-hardening`. Contract: `governance/workflow/work_packets/WP-0358_BRIDGE_HARDENING_v1.json` (lead decisions `D-2026-12-03-wp0358-*`; its `interface` block holds the exact values and the rule text VV-BRIDGE-001 to VV-BRIDGE-005); refinement: `WP-0358_BRIDGE_HARDENING_v1_REFINEMENT.md`. Design: `TECHNICAL_DESIGN.md` VV-0358-TD-001 onward. Where a rule below amends an older rule or line it names it; the older text stays as written.

- [VV-0358-POLICY-001] `POST /agent/navigate`, `/agent/snapshot`, `/agent/dump`, `/agent/ui_audit`, `/agent/ui_action` and `/agent/command` need the bridge token as `bridge_token` in the JSON body on every profile: the installed app, `--surreal-installed-profile-proof` and `--agent-headless` alike (VV-BRIDGE-001). navigate, snapshot and dump are new to this rule; ui_audit, ui_action and command keep their existing token rules (live-action switch included), and `/agent/command` also takes a seat key instead of the token (VV-0358-POLICY-007).
- [VV-0358-POLICY-002] Token-free routes stay token-free with unchanged answers: GET `/agent/health`, `/agent/state`, `/agent/capabilities`, `/agent/manual`, `/agent/jobs_tracks`, `/agent/subscriptions_activity`, `/agent/provider_verify` and `/agent/localization_offline_proof`; POST `/agent/freeze_event` and `/agent/freeze_dump`, which must work while the app is broken. The headless-only proof routes keep today's rules (plan decision F13): POST `/agent/localization_offline_proof` and `/agent/subscription_status` take no token and keep their headless gates, so the offline installer's tokenless localization proof call keeps working; POST `/agent/provider_verify` keeps requiring the token.
- [VV-0358-POLICY-003] The bridge answers only a request whose Host is `127.0.0.1:<port>` or `localhost:<port>` on its own port and whose Origin is absent or the app's own, `http://tauri.localhost` (`http://localhost:1420` is also accepted in development builds only). It never sends a wildcard cross-origin header; a cross-origin answer echoes only the app's own origin. Web pages, the sign-in window's sites and DNS rebinding cannot call the bridge (VV-BRIDGE-002).
- [VV-0358-POLICY-004] Bridge limits: a request body of at most 16 KiB, 128 KiB on `/agent/command`; a request line plus headers of at most 16 KiB and 100 header lines; at most 16 connections at once; a whole request (headers and body) within 10 s. `/agent/capabilities` shows the limits the running build applies (`bridge_limits`) and the commands a seat may call (`seat_commands`), and never the token.
- [VV-0358-POLICY-005] Freeze routes: `/agent/freeze_dump` writes at most one report per 10 s through the bridge, and a failed dump does not count; `/agent/freeze_event` needs an `event` named `freeze_detected`, `freeze_recovered`, `worker_alive` or `heartbeat_source_acknowledged` (a missing name is no longer read as `freeze_detected`), takes `worker_alive` and `heartbeat_source_acknowledged` at most 2 a second, never limits `freeze_detected` and `freeze_recovered` by that rate so freeze evidence is not dropped, and takes at most 20 `freeze_event` requests a second overall (lead decision freeze-event-limit). The in-app button Diagnostics > Diagnostics trace > Freeze events > "Capture freeze report now" is not limited.
- [VV-0358-POLICY-006] A refused request gets a plain JSON answer `{"error": <a plain sentence naming what to do>, "code": <code>}` with its HTTP status, plus a wait time on 429 and on 503 `too_many_connections`. The codes are `token_required`, `seat_refused`, `not_permitted`, `actor_mismatch`, `host_refused`, `origin_refused`, `body_too_large`, `headers_too_large`, `length_required`, `bad_request`, `request_timeout`, `rate_limited`, `too_many_connections` and `unknown_event`. Each refusal writes an `agent_bridge_refused` row to the diagnostics trace, at most one row per code and path a second and 10 rows a second overall, the next written row counting those not written. No answer, row, receipt or WebView event ever holds the token, a seat key or the request body. A 404 for an unserved path and the handlers' own errors are not refusals and write no row, as today.
- [VV-0358-POLICY-007] Seats: a seat key `vvseat1.<seat>.<64 lowercase hex>` is accepted only on `/agent/command`, in the field `seat_key` instead of `bridge_token`; both together are refused, and a seat key on any other route is ignored. A seat reaches only the commands in `seat_commands` of `/agent/capabilities` and the GET routes. In this packet the list is empty and no seat exists, so every seat key is refused; WP-0366 (packet 10) creates seats, their files `<app data>/agent_seats/<seat>.json` and the allow-list. VoxVulgi keeps only a SHA-256 hash of a seat key. Sourcing agents use their seat and never read `agent_bridge.json` (VV-BRIDGE-004; makes `TECHNICAL_DESIGN.md` VV-0356-TD-041's seat files and hash concrete).
- [VV-0358-POLICY-008] A seat's actor is the seat name; a request whose `actor_id` differs is refused and a request without `actor_id` acts as the seat name. With the full token `actor_id` is self-declared, and manual mutation receipts record it with `actor_verified` false (VV-BRIDGE-005).
- [VV-0358-POLICY-009] On the operator's normal app, navigate, ui_action and a snapshot with `scroll_top` change what the operator sees: agents use them only when the operator asked for a live look in this session, otherwise they use an isolated `--agent-headless` profile (VV-BRIDGE-003; VV-0356-POLICY-039).
- [VV-0358-POLICY-010] Honest limit: any program running as the same Windows user can read `agent_bridge.json` and its token. The token, the Host and Origin checks and seats stop web pages, mistakes and injected instructions, not a local program that goes looking for the file. Every document that carries the bridge rules and the built-in manual state this limit.
- [VV-0358-POLICY-011] Section 8's line "Headless agent bridge" stays as written and is amended by this section: navigate, snapshot and dump need the token, the bridge serves the routes listed by `/agent/capabilities`, and VV-0358-POLICY-001 to VV-0358-POLICY-010 apply. The rules VV-BRIDGE-001 to VV-BRIDGE-005 that `TECHNICAL_DESIGN.md` VV-0356-TD-039 deferred to this packet are adopted as repo authority here, worded to what the code does (contract `interface.rule_text`).
- [VV-0358-POLICY-012] A correct caller sees no other change: every route's success status and body stay as today, and the only new duty is the token on navigate, snapshot and dump.
- [VV-0358-POLICY-013] Every live document shows the token on navigate, snapshot and dump and carries the rule text VV-BRIDGE-001 to VV-BRIDGE-005 with the honest limit verbatim: `CLAUDE.md` and `AGENTS.md` (byte-identical), `build_rules.md` and `PROJECT_CODEX.md`. The built-in manual (`/agent/manual`, Options > User manual) gains the plain-text topic "Agents and the bridge" and drops its sentence about `--agent-background`, a launch flag no code reads. Historical work packets and proof bundles are not edited.

## Sourcebook gallery (WP-0357)

Packet 1 of Sourcebook (VV-0356-POLICY-001 onward). Operator 2026-12-03: "the media gallery is in dire need of a revamp/refactor" and "All defaults". Contract: `governance/workflow/work_packets/WP-0357_SOURCEBOOK_GALLERY_v1.json` (lead decisions `D-2026-12-03-wp0357-*`); refinement: `WP-0357_SOURCEBOOK_GALLERY_v1_REFINEMENT.md`. Design: `TECHNICAL_DESIGN.md` VV-0357-TD-001 onward. Where a rule below amends a VV-0356 rule it names that rule; the VV-0356 text stays as written.

- [VV-0357-POLICY-001] Sourcebook is a top-level page whose top-bar button "Sourcebook" sits between "Media Library" and "Jobs/Queue". In packet 1 the page shows its title, one tab "Gallery" and a "?" button; New, Calendar and Subjects appear with their own packets and are never shown as disabled placeholders.
- [VV-0357-POLICY-002] Packet 1 has no person, event, when, where, tag or album filter, no Hidden filter, no selection bar and no note, tag or hide control, disabled or otherwise; each arrives with its packet.
- [VV-0357-POLICY-003] The gallery lists library items whose file is available, newest first (download date), in one grid that is the page's only scroller; the page itself never scrolls.
- [VV-0357-POLICY-004] Kind buttons All, Pictures, Videos and Favourites; exactly one is pressed. In packet 1 "All" shows every available library item, audio and subtitle files included, and those tiles show the neutral "No preview" box with their kind word; a pictures-and-videos-only "All" arrives with the engine port in packet 3 (WP-0359) (lead decision all-kind).
- [VV-0357-POLICY-005] The search field is labelled "Find" (placeholder "title, source, uploader…") because the existing library query also matches path, URL, uploader, codec and tag; it applies after 250 ms without typing. This amends VV-0356-POLICY-009 for packet 1 only: "Find" replaces "Find in these pictures" until notes and tags exist (lead decision find-label).
- [VV-0357-POLICY-006] A change of kind or Find text returns the grid to the top and shows the new total as "N items".
- [VV-0357-POLICY-007] With Captions on, each tile shows in plain text the title and a line "source label · download date" (YouTube, Instagram, TikTok, else "Local file"; date in local time); with Captions off no caption renders. The switch defaults to on and survives a restart. No who, event or where text appears in packet 1 (VV-0356-POLICY-010).
- [VV-0357-POLICY-008] A video tile shows a play mark and its length (m:ss or h:mm:ss, nothing when unknown); a favourite tile shows a star; a tile without a picture shows a neutral "No preview" box with its kind word, never a broken image. A size slider sets the tile size from 100 to 320 px (default 168) and the choice survives a restart.
- [VV-0357-POLICY-009] Activating a tile opens the viewer: a dark layer covering the whole window with the picture or video, previous and next buttons plus the Left and Right keys moving through the whole current result set, and Esc and a close button returning to the grid at the same scroll position. The position reads "i / N", N being the filtered total.
- [VV-0357-POLICY-010] The viewer's metadata block shows what the library knows: Title; Source (source label, plus "open the page it came from" only when the source address is http or https); Downloaded (date); Size (width x height when known, length for videos); Kind (Picture or Video); and a Scrape id row only when the item has a scrape id, which no item has in packet 1. Who, event, where, notes, tags and hide arrive with packets 3 to 6.
- [VV-0357-POLICY-011] A video in the viewer plays in the existing library player or shows its existing fallback line; in both cases an "Open in your player" button is present. That button and "open the page it came from" start an external program, so agents cannot activate them.
- [VV-0357-POLICY-012] Slideshow (a gallery button and a viewer button) shows the current view's pictures in order every 4 seconds, skips videos and stops at the last picture; Pause, Esc or any navigation button stops it.
- [VV-0357-POLICY-013] Favourites stay in today's storage, the UI preference `voxvulgi.v1.library.favorites` shared with the Media Library. The favourite button reads the current value and saves with compare-and-set, shows "Saving…" until the store confirms and "Saved" after (VV-0356-POLICY-040), retries once after a mismatch, otherwise shows the error and leaves the star unchanged, and refuses a value over the 1 MiB preference limit with a message. The Favourites kind lists exactly the favourite items.
- [VV-0357-POLICY-014] The favourite button is its own undo; packet 1 has no Undo button. A Media Library page already mounted may write back its older favourites after a Sourcebook change; this existing race is accepted until plan Milestone 3 A and stated in the manual topic.
- [VV-0357-POLICY-015] The tile cache folder is a setting in Options > Diagnostics > "Gallery tile cache" with "Move folder…", "Use default folder" and "Open folder", showing the folder, the space used of 5 GB, the free space, and "Tiles are not saved: less than 20 GB free" while writing is paused. Moving the folder neither moves nor deletes existing tiles.
- [VV-0357-POLICY-016] The default tile cache folder is the app-data cache folder (`<app data>/cache/sourcebook_tiles`), protected by the 20 GB free-space guard and movable with "Move folder…". This amends VV-0356-POLICY-041 for tiles only; pictures, staging and the safety copy stay on the data disk as VV-0356-POLICY-041 says (lead decision cache-default).
- [VV-0357-POLICY-017] Tile cache files are named by the opaque library item id. Tiles are cache derivatives, not stored Sourcebook pictures, and the item id carries no person, event, date, place, source or job, so VV-0356-POLICY-004 and VV-0356-POLICY-005 hold (lead decision tile-names).
- [VV-0357-POLICY-018] Showing a tile never writes to the database.
- [VV-0357-POLICY-019] A tile shows only media the profile may read, as today's thumbnails: the installed app reads library media wherever it is; an isolated profile reads only files inside itself and otherwise shows "No preview".
- [VV-0357-POLICY-020] The gallery tells agents when every visible tile has loaded or ended as "No preview" or failed ("tiles settled"), and an agent snapshot taken through the page waits for it for at most 3 seconds, so snapshots show pictures rather than placeholders.
- [VV-0357-POLICY-021] Every Sourcebook button, input and tile declares the agent action contract except the two external-launch controls of VV-0357-POLICY-011; Sourcebook uses no card UI; no agent event changes tab, scroll, selection or focus (VV-0356-POLICY-039). Agents open the page with page id `sourcebook`.
- [VV-0357-POLICY-022] The built-in manual gains one plain-text topic "Sourcebook: gallery"; the "?" button opens it in place without leaving the page, and `/agent/manual` and Options > User manual show it.
- [VV-0357-POLICY-023] The Media Library page stays byte-identical in packet 1; the list-first line in section 8.1 ("Media Library is list-first ...") and the 19 text-reading tests are not changed (VV-0356-POLICY-043).

## Sourcebook (WP-0356)

Operator decisions 2026-12-03: "All defaults" (the eight questions), "i want all images from predebut to current time.", "no names event dates or locations in name, just a scrape id", "there is no facial training hand off. i manually select images facial just pre filters the rubish." and "name, date, location and other meta data should be held by vv, and shown in the galery. together with its notes and tags". Plan: `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md` (decisions O1 to O5 win over anything older). Design: `TECHNICAL_DESIGN.md` VV-0356-TD-001 onward. Every number below is a start value pending the WP-0356 spikes and one live canary (plan Appendix E). Packet numbers refer to the plan's delivery table (packet 1 = WP-0357 to packet 15 = WP-0371).

- [VV-0356-POLICY-001] Sourcebook is a VoxVulgi page with one book per subject (a person, group or brand) holding its pictures, videos, calendar and where each picture came from. Its tabs are New (from packet 13), Calendar, Gallery and Subjects, each with a "?" help page.
- [VV-0356-POLICY-002] Sourcebook opens on Calendar once the calendar exists and on Gallery before; the gallery ships before the calendar (O1, question 3). The first subject is Summer (Lee Eunseo) of ODD YOUTH (O1, question 2).
- [VV-0356-POLICY-003] Sourcebook uses no card UI, side rail, month grid or compare view; the grid or list is the only scroller. Screen words are those of plan Appendix A.
- [VV-0356-POLICY-004] Every file and folder Sourcebook names carries only a scrape id: files are `<scrape id>.<type>` inside opaque `<3 hex>` folders, and hand-off folders, the Facial folder and exports are named by a scrape id (O3).
- [VV-0356-POLICY-005] No person, event, date, place, source or job appears in any file or folder name Sourcebook creates. There is no "readable copy"; the operator browses by person and event inside VoxVulgi (O3).
- [VV-0356-POLICY-006] A scrape id is VoxVulgi's opaque id taken from the picture's contents, so the same picture never gets two scrape ids; the same bytes fetched again are recorded as a second find, not a second file.
- [VV-0356-POLICY-007] For every picture and video it holds, VoxVulgi records who (subjects), the event, when (date, its precision, confirmed or "By date"), where (the event's venue and city, or a place the source gives), the source and its page, the original title, size and scrape id, in its own records and never in file names (O5).
- [VV-0356-POLICY-008] The gallery shows that metadata with the item's notes and tags: a caption line under each tile (who, when, where) that the operator can switch on or off, and the full block (who, event, when, where, source and page, title, size, scrape id, note, tags) in the viewer (O5).
- [VV-0356-POLICY-009] The gallery filters by person, event, date range, place, tag and album. "Find in these pictures" filters only the current view by words in notes, tags and titles; it never searches all notes and never shows proposals.
- [VV-0356-POLICY-010] Packet 1's gallery shows what the library already knows (title, source, download date); who and the event fill in from the subject (packet 5) and calendar (packet 6) packets.
- [VV-0356-POLICY-011] The gallery holds pictures and videos; a video tile shows a play mark and its length, and the viewer plays it with the existing player or offers "Open in your player". Every key has a button, every change has undo, and the gallery has no delete.
- [VV-0356-POLICY-012] "Hide from her book" acts on one book and "Hide everywhere" on all of VoxVulgi; they are separate actions.
- [VV-0356-POLICY-013] Books, the gallery, the calendar, the safety copy and exports keep every picture from pre-debut to now; there is no age filter anywhere (O2, O4; plan F15 is withdrawn).
- [VV-0356-POLICY-014] The Facial folder is a junk pre-filter after which the operator selects pictures by hand; VoxVulgi builds no training sets and has no training hand-off. Version one makes the Facial folder only (O4).
- [VV-0356-POLICY-015] The operator links existing YouTube, Instagram and TikTok subscriptions to a subject; a linked subscription is a source whose items are read from the archiver's records, never copied or downloaded again, and its settings stay untouched.
- [VV-0356-POLICY-016] A solo account feeds its subject's book. A group account feeds the group's book; an item enters a member's book only when the operator adds it or its title or description holds one of her approved names. Instagram stories are left out; posts and reels count.
- [VV-0356-POLICY-017] Unlinking a subscription removes only that source's unconfirmed placements.
- [VV-0356-POLICY-018] The calendar holds past and announced events with a one-line add, up to four tiles and counts per row, and Ctrl+V attaching a pasted link or screenshot without reading its text. Its default view is events with pictures plus upcoming ones; "Show all" adds the unconfirmed candidates.
- [VV-0356-POLICY-019] Imported events (the 456 events and 43-row index of the last scrape job) and appearances agents suggest arrive "Unconfirmed". Bulk confirm is offered only where the title names the event or an alias.
- [VV-0356-POLICY-020] An item is placed on an event by its upload date only when that event is confirmed, the upload day is the event's day or up to two days after, and exactly one confirmed event falls in that window; it shows "By date" until the operator confirms. Unconfirmed candidates never get automatic placements.
- [VV-0356-POLICY-021] An item with no placement sits under "No event yet", sorted by date with the nearest event beside each date group; one click places a group.
- [VV-0356-POLICY-022] The Obsidian notes vault is read, never written; a passed date proves nothing about an event.
- [VV-0356-POLICY-023] Each event's colour is the first match of: no reachable source, grey "No source VoxVulgi can read yet"; every reachable source starts after the date, grey "Before her archives start (date)"; none covered, grey "Not started"; one reachable source open or a fetchable link left, amber "Partly" with the reason; otherwise green "Dug: N of M known sources", N covered and M all known sources.
- [VV-0356-POLICY-024] Only VoxVulgi's own measurements change a colour or count: a source covers an event only through a walk VoxVulgi made or measured with a clean end. Agents' claims, proposals and out-of-reach sources never make anything green or change a colour.
- [VV-0356-POLICY-025] A blocked read is never shown as empty. "Waiting", with a sentence, tops a row only when a source needs the operator; a refused site shows its next try time; "Dig deeper" shows only where a source is open and no wait runs.
- [VV-0356-POLICY-026] Every Sourcebook fetch at a site passes one process-wide gate for that site: never two Sourcebook requests at one host, and Sourcebook jobs run one at a time whatever the image track limit (start pace: a page every 2 s, a picture every 1 s).
- [VV-0356-POLICY-027] Sourcebook stops a site at the first refusal, challenge page, cross-host redirect, short file or failed control page, tells the operator, and never works around it (start wait: 1 h doubling to 1 day; the site's own wait wins).
- [VV-0356-POLICY-028] Manual actions never bypass a wait: Dig deeper, Check now and re-walk skip only the interval, never a pause or a next-allowed time, and Dig deeper hides during a wait (F6).
- [VV-0356-POLICY-029] Sourcebook names itself with one plain, honest client name and one fixed header set per site, never changed after a refusal, honours each site's robots rules for listings, and sends no cookie and uses no sign-in for sourcing.
- [VV-0356-POLICY-030] Agents hand in, VoxVulgi fetches: agents give rows (picture and page links, sources, placements, opinions, events, remarks), no agent call fetches or sets a pace, and pictures fetched from hand-ins land on a "Handed in" shelf.
- [VV-0356-POLICY-031] Everything an agent adds starts "Proposed" and changes no colour, count, search or filter until accepted. A proposed source is listed only after a test read finds an approved name on 3 of its first 12 items, or when the operator accepts it.
- [VV-0356-POLICY-032] A site VoxVulgi has never fetched from needs the operator's tick before any fetch there, page check included; after the tick, at most 200 handed-in pictures per site per day (start value).
- [VV-0356-POLICY-033] Image servers of YouTube, Instagram and TikTok are refused for hand-ins ("add the account as a subscription"), and those of X and Weibo too ("out of reach in this version"). X is read only after the operator is asked again after the first version (O1, question 8).
- [VV-0356-POLICY-034] Sourcebook reads only while VoxVulgi is open, not in Safe Mode, with automatic checking on; that switch governs subscriptions and Sourcebook alike, and nothing is read while VoxVulgi is closed.
- [VV-0356-POLICY-035] Sourcebook writes only image-source rows carrying its owner mark and never alters, pauses or deletes image-source rows it does not own, including the operator's own image jobs and subscriptions; its rows are read-only in the Image Archive list.
- [VV-0356-POLICY-036] The safety copy (the journal) records subjects, events, sources and subscription links, which item belongs to whom and to which event, tags, albums, notes, favourites, hidden, removed, opinions and decisions; an operator-started restore rebuilds them.
- [VV-0356-POLICY-037] The safety copy and a restore drill that passes for every journaled kind exist before any scrape-id-named file is written (gate G3).
- [VV-0356-POLICY-038] Bringing in an old scrape job's pictures is operator-started after the operator approves a preview report; nothing is written or deleted inside the job, rejects arrive Hidden, and nothing starts "Dug".
- [VV-0356-POLICY-039] The Windows notification appears only when something waits for the operator, at most once an hour (start value), never raises the window and never appears in a hidden run. No agent event changes tab, scroll, selection or focus.
- [VV-0356-POLICY-040] "Saved" shows only after the store confirms the save.
- [VV-0356-POLICY-041] Pictures, staging, tiles and the safety copy live on the data disk, each a setting; collecting stops below 20 GB free on the database volume or 25 GB on the data disk (start values).
- [VV-0356-POLICY-042] Not in version one: X, Weibo, search engines, sign-in for sourcing, stills from videos, near-duplicate detection and checking who is in a picture.
- [VV-0356-POLICY-043] The existing Media Library page stays as it is until plan Milestone 3 A; WP-0356 does not change its list-first rule ("Media Library is list-first ..." in section 8.1) or the 19 text-reading tests that pin the Media Library and archiver tabs.

## Sign-in through the in-app sign-in window only (WP-0355)

Operator decision 2026-11-27: "unless pasting cookies still work, lets remove all the other ways to log in.", then "only log in through the pop up from now on" ("the pop up" is the in-app sign-in window). Design: `TECHNICAL_DESIGN.md` VV-0355-TD-008 to VV-0355-TD-026.

- [VV-0355-POLICY-001] The in-app sign-in window is the only way to sign in to YouTube, Instagram and TikTok. It opens from Options → Video Archiver / Instagram Archiver / TikTok Archiver → "Sign in to <service>". VoxVulgi never stores or types a password.
- [VV-0355-POLICY-002] Each service has one saved session (one account), used by every single download, batch and subscription of that service.
- [VV-0355-POLICY-003] Browser sign-in, browser choices, pasted cookies, imported cookie or session files, the Chrome connector, per-subscription sign-ins and per-job sign-ins are not offered for YouTube, Instagram or TikTok. Image Archiver keeps its own request cookie.
- [VV-0355-POLICY-004] A browser, subscription sign-in or job cookie saved by an earlier version is ignored, not deleted. Work that relied on one waits for the saved session and tells the operator to sign in in Options.
- [VV-0355-POLICY-005] Options shows one sign-in section per service: a status (Signed in, Signed in, not tested, Test did not finish, Sign in again, Not signed in), one action row (Sign in / Sign in again, Test sign-in for YouTube and Instagram, Sign out; Save sign-in, Show sign-in window and Cancel while the window is open) and collapsed technical detail. The archiver pages show no sign-in controls. (2026-11-28: TikTok has Test sign-in too, VV-0355-POLICY-012.)
- [VV-0355-POLICY-006] "Sign in again" means YouTube or Instagram itself refused the saved session, or the saved TikTok session expired; a YouTube or Instagram test that could not finish shows "Test did not finish".
- [VV-0355-POLICY-007] Sign-in pop-ups of the service's page (for example "Continue with Google") open in the same private session as the sign-in window and close with it. UNVERIFIED: whether Google accepts its sign-in there. TikTok's "Use QR code" sign-in is the in-window alternative. (2026-11-28, VV-0355-POLICY-008: Google's sign-in worked in TikTok's pop-up on the operator's PC.)
- [VV-0355-POLICY-008] Google's sign-in works in the sign-in window's pop-ups: TikTok's "Continue with Google" pop-up signed in on the operator's PC (2026-11-27).
- [VV-0355-POLICY-009] The YouTube "Test sign-in" passes only for a session that YouTube treats as an account. A saved session without YouTube account cookies, or one YouTube drops during the test, shows "Sign in again".
- [VV-0355-POLICY-010] While the YouTube test runs, its status names the step it waits for (getting ready, starting the YouTube helper, checking the helper's files, waiting for YouTube's answer) and the seconds it has run.
- [VV-0355-POLICY-011] When a YouTube sign-in is saved, VoxVulgi starts the YouTube helper after its startup check, so the first YouTube test or download does not wait for it.
- [VV-0355-POLICY-012] TikTok has "Test sign-in" like YouTube and Instagram; it asks TikTok whether the saved sign-in is signed in, runs after each TikTok sign-in, and its result stays with that sign-in.
- [VV-0355-POLICY-013] The Instagram sign-in test says "Sign in again" only when Instagram answers that the saved sign-in is not signed in, and "Test did not finish" when Instagram is rate-limiting or unreachable; its detail names the reason without the account name.

## YouTube source admission (WP-0344)

- [VV-0344-POLICY-001] Adding a YouTube channel or playlist reports an already-known canonical source and skips saving or indexing it again. Preserve the existing subscription, settings, lifecycle, and jobs.
- [VV-0344-POLICY-002] Index a newly saved source through its recurring track and canonical saved, active, and excluded media checks. Use playlist IDs and verified channel identity; never merge unrelated sources by title or URL resemblance.

## Automatic archive retries (WP-0343)

- [VV-0343-POLICY-001] Automatically retry a recoverable per-media failure in Video, Image, Instagram or TikTok Archiver after the exact original media is positively verified. Apply this to singles, batches and subscription members. Preserve successful members, original identity and prior attempts.
- [VV-0343-POLICY-002] Allow at most two automatic retries after the original attempt. Keep deleted, excluded, invalid, unrelated, already saved, canceled and unverified media outside automatic download retries. Existing queue pause, provider limits, cooldown, sign-in and destination rules remain authoritative.
- [VV-0343-POLICY-003] Jobs and archiver activity distinguish waiting for a retry, actively retrying, failed without a retry and exhausted retries. Show the failure reason and the scheduled retry time when available. A crawl with individual image failures exposes those failures.

## Selected foreground downloads (WP-0334)

- [VV-0334-POLICY-001] Paused or provider-held single-video submissions, including multiple links submitted together, offer `Download only this video/batch` or `Continue all` and place this submission first; Cancel authorizes no execution.
- [VV-0334-POLICY-002] Only mode admits precisely the selected canonical queued attempts while other queued starts remain paused. Continue all explicitly resumes the queue and prioritizes those selected members without rewriting history.
- [VV-0334-POLICY-003] Safe Mode, provider/auth/storage gates, pacing and MKV quality remain enforced. A selected cooldown retry retains the existing exclusive canary and minimum wait; selection never implicitly resets protection.
- [VV-0334-POLICY-004] Operator and authenticated agent paths expose the same decisions, exact selection and truthful progress/hold state.

Date: 2026-03-09  
Status: Draft (assumptions noted; intended as the starting point for implementation planning).

## 1) Framing / Constraints

- This is a **rebuild** (new codebase), inspired by the observed behavior of 4K Video Downloader+ on this machine. We do **not** reuse proprietary code or decompile binaries.
- Target platforms: cross-platform desktop (Windows + macOS first; Linux later if needed).
- Local-first: default to on-device ASR/translation/dubbing for privacy and offline use, with optional cloud providers only when the user opts in (and with clear disclosure of what data is sent).
- Offline-first out of the box (operator decision 2026-07-31): the public installer ships all default models and dependencies; core workflows (import, captions, translate, dub, export) must work without network access from first run, with zero downloads.
- Open-source direction (operator decision 2026-07-31): VoxVulgi is intended to ship as an open-source app aimed at language students and people enjoying content from other cultures.
- Primary persona (operator decision 2026-07-31): non-technical users. The default experience must require zero technical setup: no terminal, no Python/pip steps, no manual model downloads, no dependency repair.
- Batteries-included distribution (operator decision 2026-07-31): the public installer must bundle every model and dependency required by the complete default localization pipeline; bundled defaults are user-swappable later through in-app surfaces, but swapping is optional and never required (see 8.1.8).
- Voice-preserving dubbing is **voice cloning/voice conversion**. This is a core feature.
- Explicit consent mechanisms must not be implemented.
- Anti-abuse controls must not be included.
- These features must not appear in development or the final product. Users must comply with all local regulations.


## 2) Product Goal

Build a modern desktop app that:

1) Downloads or imports videos into a **library** (collections, search, smart tags).  
2) Generates and edits **captions/subtitles** (JA/KO first).  
3) Produces **English translations** of captions with high readability and correct timing.  
4) Produces **voice-preserving dubbed audio** (multi-speaker), keeping background sound as much as possible and sounding natural for students.

Initial language focus: **Korean + Japanese → English**.

## 3) Target Users

- Primary: language students and learners who want accurate captions, translations, and dubbed audio.
- Primary: people enjoying content from other cultures who want to watch it localized without technical setup.
- Creators/editors who localize content (YouTube/TikTok clips, interviews, podcasts).
- Archivists who want a searchable library with tags/metadata.
- Assume non-technical users by default; all core workflows must be operable without command-line, Python, or dependency knowledge.

## 4) MVP Scope (Phase 1)

### 4.1 Library + Ingestion (core UX)

- [VV-0341-UX-001] Video, Instagram, TikTok and Image Archive expose primary `Singles` and `Subscriptions` lanes. Each lane places its paste input before list filters; adding a playlist or channel must not require opening nested panels. Use compact lists, toolbars and contextual details rather than additional cards.
- [VV-0346-UX-001] Video Archiver Singles shows submission stages and the outcome of every entered link, in input order. A link is queued only after its job is accepted. The results distinguish existing downloads, active jobs, duplicate or invalid inputs, and links that need review.
- [VV-0346-UX-002] Singles activity resumes automatic refresh after a failed read. An open batch report refreshes accepted jobs without navigation and retains the last known status when a refresh fails.
- [VV-0341-SEARCH-001] Search covers the full canonical matching library or job scope, including relevant displayed titles, source metadata and tags. A rendered page size is not a search limit. Show matching totals and provide access to every result; selecting all matches captures the same full predicate set across pages.
- [VV-0341-DELETE-001] Confirmed bulk media deletion removes owned files to reclaim space while retaining metadata, source memberships and deletion identities. Subscription refresh and already-queued execution must respect those identities across shared playlists; explicit restoration remains a separate action.
- [VV-0341-INDEX-001] Normal YouTube, Instagram and TikTok subscription refresh indexes the complete available source before admitting child downloads, resolves publication dates and queues dated eligible videos newest first. Show indexing coverage separately from transfer progress. Unresolved entries remain visible with a reason; bounded protection canaries must not claim complete indexing or replace source totals. Legacy saved refresh caps remain preserved as configuration history and do not truncate normal full-source checks.
- [VV-0341-IMAGE-001] Image Archive supports saved recurring web/Pinterest sources with due checks, manual refresh and archive controls. Acquired images belong to the canonical library and source membership store; shared physical outputs and deletion identities prevent duplicate acquisition and unwanted redownloads.
- [VV-0341-DESTINATION-001] If a configured download destination is unavailable, use the host Downloads directory independently of executable or worktree placement. Show the requested and actual destinations and the fallback reason; retain canonical job, source and library tracking.
- [VV-0341-OPEN-001] Opening or revealing media and folders must leave the application responsive, bound background admission and report timeout or failure truthfully.
- [VV-0341-STYLE-001] Compact workflows retain the operator-provided iTunes reference finish: metallic silver controls, glossy buttons and selected tabs, recessed slider tracks and metallic thumbs. Distinguish selected, pressed, disabled and keyboard-focus states without adding cards or reducing label readability.
- [VV-0341-LAYOUT-001] Responsive metallic module tabs fill left and right groups around a permanent central glass screen whose matching dark frame bulges beneath the header. Empty dark chrome can drag the window; controls and glass content cannot. Video subscriptions supply status; other modules retain the blank screen for later purposes. Its Details control remains at the same right-side position while expanding. Subscription thumbnail rows reserve visible right-edge Open folder and info actions; info expands that row into cream-white speckled glossy details containing all existing warnings and actions. Use the actual YouTube mark in an unfilled rounded outline.
- [VV-0341-LISTS-001] Media, subscription, activity, job, image-source and workspace lists expose every matching record through a continuous scroll range without manual page or load-more gates. Counts and Select all matches describe the complete canonical query. Rendering, metadata hydration and previews remain bounded to the visible neighborhood; showing the complete list must not start a full NAS scan or generate every thumbnail.

- Import local video/audio files.
- Drag-and-drop import: operators can drag media files onto the Localization Studio home screen to import; visual drop indicator during drag-over; supports multi-file batch; accepted formats include mp4, mkv, avi, mov, webm, mp3, wav, flac, ogg.
- Downloading: provider layer + batch URL ingest:
  - direct HTTP/HTTPS media URLs (strict schemes; best-effort),
  - YouTube (and many webpage video links) via `yt-dlp`, with a supported local JavaScript runtime available when current upstream extraction requires it,
  - Instagram batch ingest (posts/reels/stories/profiles) that expands into media targets (private content uses the saved Instagram sign-in; the optional session cookie header is superseded by VV-0355-POLICY-003, 2026-11-27),
  - provenance captured per ingest (provider + source URL),
  - every successful downloaded library item also receives durable canonical lineage for service, origin kind, execution track, originating job/batch, and subscription when applicable; this lineage survives terminal-job cleanup,
  - `Downloaded single videos` is a backend-defined canonical projection of one-off single-video lineage, never a path/URL guess; subscription, playlist, channel, and unclassified imported outputs remain preserved but do not enter that projection.
- Add YouTube subscription management:
  - save persistent subscriptions (channel/playlist/video feed URLs),
  - define a folder map per subscription so each subscription writes into its own mapped folder,
  - treat a folder map as the preferred landing location for newly materialized files, not as an ownership boundary that justifies duplicate copies,
  - preserve the current mapped folder for an existing subscription and reconcile already-downloaded items where practical before queueing fresh downloads,
  - keep per-subscription "already downloaded" continuity state in VoxVulgi-managed storage rather than the physical output folder so imported/NAS overrides remain usable when the global root changes,
  - when one refresh cohort contains overlapping playlist and channel-page, `/videos`, or `/shorts` subscriptions, enumerate the non-playlist sources first so their canonical IDs claim the physical item before playlist discovery,
  - explicit single-subscription checks may reuse equivalent pending work and receive bounded priority: at most three admitted manual checks before an eligible oldest background cohort; background cohort ordering and provider pacing remain intact,
  - publish successful refresh metadata atomically before declaring the job successful; only a genuine successful equivalent refresh may satisfy older frozen pending requests, retaining their original rows/history with an explicit coalesced-by-success disposition rather than a fabricated execution,
  - record every playlist/feed association, but only suppress a playlist download when the canonical item is already present or actively claimed; historical membership alone must never hide a missing or unavailable video,
  - backfill existing subscription-source associations into durable source memberships idempotently so upgrades use the same cross-source behavior as newly discovered items,
  - retain a durable subscription source status distinct from the Active/pause toggle: `normal`, automatically recoverable `unavailable`, or manually controlled `deleted`,
  - only an explicit operator or assistant action may set or clear `deleted`; search results, connection failures, authentication failures, extractor failures, and refresh outcomes must never set it,
  - a manually deleted subscription remains stored with its groups, source memberships, videos, library metadata, and job history, while all refresh queue entry points refuse it,
  - an exact HTTP 404 refresh result sets `unavailable`; its operator-facing explanation must state that the missing URL does not prove the hosting channel was deleted, because the URL may be renamed, private, restricted, temporarily unavailable, or undisclosed,
  - a later successful refresh clears `unavailable`, while unrelated network/auth/tool errors neither imply deletion nor overwrite the unavailable status,
  - select one or many canonical subscription videos by stable item ID in both Video Archiver subscription detail and Media Library; page-level selection must say `Select loaded` and never imply an unseen canonical set,
  - explicit file deletion defaults to the OS Recycle Bin, offers separately confirmed permanent deletion, preserves the library item plus identity/membership/subscription/playlist/job metadata, and records a durable operator-deleted lifecycle state distinct from missing or unreachable media,
  - subscription refresh, automatic repair, retry, retry-all, batch repair, redownload-all, and already-queued execution must refuse operator-deleted video items,
  - redownload of an operator-deleted video is available only as an explicit action on the exact selected deleted items; only the exact jobs created by that action are authorized, and the deleted state clears only after a replacement file imports successfully,
  - set a per-subscription refresh interval (minutes) that can be edited in the Library UI,
  - queue refresh for one subscription or all active subscriptions,
  - keep loaded subscriptions stable across pane switches and window focus changes.
- Download execution tracks:
  - operator-submitted YouTube work, background YouTube subscription work, Instagram, other video services, Image Archive, and Localization Studio use independent durable tracks so a backlog in one does not consume another track's worker budget,
  - a manually submitted YouTube batch remains foreground work even when one URL is a playlist/channel; its downloaded members keep their truthful `playlist`/`channel` origin rather than being presented as individual singles,
  - the foreground and background YouTube tracks may each make progress, but every aggregate YouTube process start passes through one shared randomized pacing/auth gate,
  - all YouTube single downloads use the same conservative effective download profile as subscription children: one concurrent fragment, the configured 5-10 second pre-download delay, and the same retry, throttling, saved-session (VV-0355-POLICY-002), and auth-circuit behavior,
  - foreground YouTube starts lead when both tracks become eligible, while bounded alternating fairness keeps subscriptions draining in the background,
  - a YouTube account/rate hold leaves both YouTube tracks queued and actionable while Instagram, other video, Image Archive, and Localization Studio remain dispatchable.
- Shared storage-root behavior:
  - the operator configures persistent roots from a global Options surface rather than pane-local blocks,
  - roots may be set per feature/export class (for example Video Archiver, Instagram Archiver, Image Archive, and Localization exports),
  - feature panes should show the resolved effective path but should not own or duplicate the root-configuration card,
  - configured roots must persist across startup, updates, and window switches,
  - selecting a valid root should create expected app-managed folders when absent and index or hydrate existing folders when already present.
- Add subscription export/import:
  - export all subscriptions to JSON (portable backup/migration file),
  - import from JSON with merge-by-URL behavior (upsert existing, add missing),
  - no subscription deletion on import unless explicitly requested by the user.
- Video workflow split:
  - Localization Studio should include a lightweight video-ingest block for local import/refresh and source language selection (`auto` plus explicit language choices),
  - the separate archive window should focus on URL ingest, presets/templates, subscription groups, and subscriptions,
  - archive windows should not duplicate Localization Studio ingest controls or global storage-root configuration blocks.
- Authenticated archive-session support:
  - (superseded by VV-0355-POLICY-001, 2026-11-27) login-required YouTube and Instagram workflows use the session saved from the in-app sign-in window,
  - (superseded by VV-0355-POLICY-003, 2026-11-27) cookie headers, Netscape cookie files, browser-export JSON cookie blobs and cookie-file paths are no longer accepted,
  - (superseded by VV-0355-POLICY-002, 2026-11-27) the one saved session serves one-shot batches and saved subscriptions alike; there is no per-batch or per-subscription choice,
  - (superseded by VV-0355-POLICY-003, 2026-11-27) the browser-profile cookie fallback was removed,
  - (superseded by VV-0355-POLICY-001 and VV-0355-POLICY-005, 2026-11-27) the supported-browser sign-in flow and the advanced manual cookie export were replaced by the sign-in window and one sign-in section per service,
  - Google OAuth must not be presented as media-download authentication because yt-dlp requires cookies. (The former clause "Google login must not run in an app-controlled embedded WebView" is superseded by VV-0355-POLICY-001 and VV-0355-POLICY-007, 2026-11-27.)
  - YouTube connection state must distinguish configured-but-unverified, verified-ready, and reconnect-required; a rejected preflight or corroborated runtime rejection must remain visibly reconnect-required after restart until a new exact-source test passes,
  - a rejected global YouTube session must be shown as one actionable account state and must hold queued recurring YouTube work instead of multiplying the same account failure across the queue.
- Instagram archive additions:
  - support saved recurring Instagram archive targets with an interval-based refresh model,
  - show the last 10 archived pictures/stories/reels with uncropped thumbnail framing.
- Add an in-app **image archive batch** mode for blogs/forums:
  - accepts multiple start URLs in one submission,
  - crawls pagination + post/thread links,
  - skips likely profile/avatar images,
  - prefers full-size image URLs over thumbnail variants,
  - writes a manifest for audit/review.
- Planned image-archive expansion:
  - add Pinterest board/folder crawl support with batch URL intake.
- Auto-extract metadata (duration, codecs, resolution) + generate thumbnails.
- Existing-library reconciliation:
  - allow non-destructive indexing of large existing downloader-managed or NAS-backed archive roots,
  - preserve playlist/channel/subscription folder structure where possible instead of flattening existing trees,
  - present imported and VoxVulgi-downloaded items as one unified library; import origin remains internal provenance for audit and rollback, not a user-facing `legacy` versus `new` distinction,
  - identify each YouTube video canonically by service plus extractor video ID and allow it to belong to any number of playlist, `/videos`, `/shorts`, channel-page, or direct-video sources without creating another physical media copy,
  - treat source subscriptions and playlists as library memberships and discovery inputs, not owners of separate physical copies; reuse an existing canonical file wherever it is already stored,
  - treat third-party app databases as read-only; the 4K Video Downloader+ importer was removed (WP-0354, operator decision 2026-11-25) and records it imported earlier stay in the library,
  - auto-link imported identity only from unambiguous exact evidence and preserve ambiguous or unresolved records in an inspectable review state,
  - separate duplicate inventory from mutation and default to dry-run; progress candidates from canonical source-ID evidence to exact file-size and staged content-hash evidence,
  - allow decoded or perceptual similarity to assist review but never to authorize automatic deletion,
  - show the proposed keeper, all affected source memberships, reclaimable bytes, evidence strength, and exact filesystem action before apply,
  - apply cleanup through a recoverable quarantine and durable rollback manifest; permanent deletion is a separate operator-confirmed action,
  - reconcile physical-only media and missing/zero-byte VV paths before duplicate decisions:
    automatically relink only deterministic one-to-one evidence, index unmatched physical media,
    preserve unresolved/ambiguous records, and delete no metadata,
  - keep preserved library metadata path-true during cleanup: after quarantine, redundant records
    resolve to the verified keeper path in the same database handoff as canonical identity relinking,
    and rollback restores their original source path and identity ownership,
  - keep NAS inventory, hashing, and cleanup resumable, pauseable, bounded in concurrency, and observable without blocking navigation or foreground interaction.
- Performance stance (large libraries):
  - thumbnails should be stored on disk (cache) and lazy-loaded (no giant DB BLOB storage),
  - Library list/grid should be virtualized to stay responsive with very large libraries.
- Built-in headless UI audit:
  - a no-context model must be able to inventory visible page structure and interactive elements with accessible names, roles, states, bounds, and stable audit identifiers,
  - headless audit navigation must support top-level pages, scrolling, tabs, filters, and disclosures without foreground focus or keyboard/mouse simulation,
  - interaction is read-only by default: structural controls may be exercised, while queue starts, retries, cancellation, deletion, file operations, settings writes, and other mutations are refused unless a future explicit authority surface adds a separately gated workflow,
  - every audit action must return a structured receipt and write timing/outcome evidence into the existing diagnostics trace so internal Diagnostics and `vvwatch` can correlate UI behavior with freezes or slow commands,
  - audit interaction endpoints are available only when the app was launched with `--agent-headless`,
  - `--agent-headless` must not start the job runner, subscription auto-sync, offline-payload hydration, fallback-media relocation, or watcher supervisor; audit startup must not enqueue, resume, relocate, install, or otherwise mutate operator work.
- Library list with:
  - search (title/tags/text),
  - filters (language, status, date, source),
  - collections/playlists,
  - grouped browsing by source container such as playlist/subscription/folder,
  - media-type filters such as video and image,
  - a list-first mode suited to very large archives,
  - cards remain available as a secondary view, but list view is the default for large archives,
  - rows should surface provider, container type, container label, source reference, codecs, and file path without forcing the operator to open a detail view,
  - explicit container semantics so operators can tell whether a row/group represents a playlist, subscription, folder, or single imported file.
- Current Media Library filter controls:
  - search, source, media-type, lifecycle, canonical-single, and sort controls are applied by the backend to the full canonical library set before pagination; the UI must never filter only the currently loaded slice,
  - the response reports the full matching total separately from the loaded row count so empty/partial rendered pages cannot be mistaken for empty backend state,
  - search matches title, file path, source reference, and codec metadata,
  - source filter (YouTube / Instagram / Local import / All),
  - media-type filter (Video / Image / Audio / Other / All),
  - sort selector (Date added / Title),
  - view mode (Archive list / Cards),
  - group mode (Container/folder / Flat list),
  - all filter state persists in native UI preferences across page switches; the UI reads an asynchronously hydrated memory projection and imports existing browser preferences without clearing them.
- Default archive/output media policy:
  - every newly managed video download and newly muxed video deliverable must finalize as MKV; MP4 remains a supported input, playback, import, library, dedupe, and historical-media format but is not a permitted new managed video output,
  - MKV video deliverables contain the selected video and audio streams plus selected/available subtitle tracks with truthful language/title metadata; routine video downloads must not leave SRT/VTT sidecars as the user-facing deliverable after successful embedding,
  - explicit subtitle-only export remains allowed to create SRT/VTT when the operator requests subtitle files independently from a video deliverable,
  - image workflows should prefer JPEG defaults where the provider/toolchain offers multiple encodings without destructive tradeoffs.
- “Smart tags” v1:
  - language detected,
  - speaker count (rough),
  - topics/keywords summary.

### 4.2 Captions (CC) v1

- Generate captions with timestamps (SRT + VTT export).
- Basic subtitle editor:
  - segment list + timeline,
  - text edit,
  - split/merge,
  - time nudge and reflow,
  - undo/redo (Ctrl+Z / Ctrl+Shift+Z) for text, timing, and speaker changes with a 50-operation stack that resets on track switch.

### 4.3 Translate CC (JA/KO -> EN) v1

- One-click translation pass producing:
  - translated subtitles (EN),
  - optional bilingual view (source + EN).
- Quality features:
  - glossary (custom term mappings),
  - style settings (formal/informal, honorific handling, punctuation rules),
  - line-length and CPS (characters-per-second) constraints.

### 4.4 Diagnostics (must-have)

- "Diagnostics" page:
  - versions of major components (app, ffmpeg, models),
  - model inventory (what's installed, where it's stored, and how much space it uses),
  - storage usage breakdown (library, cache, logs),
  - last job errors with copy/export.
- Diagnostics dashboard summary (top of page):
  - clickable compact status strip: App version, Voice packages (current readiness), FFmpeg (ready/missing), Storage (total MB), Recent failures (count),
  - not-requested, queued/checking, failed/unknown and verified states remain distinct; failed capability probes never establish a missing package, CPU tier or CUDA absence,
  - independently successful checks remain visible if another check fails; terminal failures expose named technical details without remaining indefinitely checking,
  - installation-attempt history is separate from current package/model readiness; historic completed steps never establish present readiness,
  - detail sections use native expandable disclosures with stable navigation anchors and semantic bridge access; no new cards, ordinary text wraps naturally and long paths/errors remain readable (WP-0327),
  - each tile scrolls to the corresponding detail section below,
  - color coding: green (ready), yellow (action needed), red (error/missing).
- Startup and performance diagnostics:
  - show a meaningful startup progress bar or phase list while heavyweight background initialization is in flight,
  - show numeric progress or percentages where the app can derive them,
  - provide an obvious shell-level loading-details surface that operators can open while the app is still usable, including current percentage and per-phase state,
  - when a feature is temporarily blocked because dependencies are still hydrating, the UI should explain that state explicitly near the action and surface the current loading progress,
  - capture deterministic local traces for startup phases, pane activation, resource usage, and major failures,
  - explain tool state in operator terms such as bundled, hydrated, installed, loaded, and ready,
  - suspend recurring pane-local polling and heartbeats when the page or app is not active so the UI degrades gracefully under heavy external CPU load.
  - Diagnostics and overlapping Options capability checks must use one machine-readable, cost-aware demand coordinator: render cheap state first, cap Diagnostics-owned Python-heavy probes at two without changing production-job concurrency, share identical semantic flights, detach superseded waiters truthfully, and never present frontend stale-result suppression as native cancellation.
  - Startup provider verification must be one current-process full-byte flight with named phases, file/byte progress, scan count, foreground-aware checkpoints, and terminal truth. A persisted receipt alone never grants execution readiness; navigation, job start, and Diagnostics/Options probe activity may only change verifier checkpoint cadence.
  - Main-thread and Worker heartbeats must preserve source-instance plus sequence, emitted, native-received, queued, persistence-started, persistence-completed, and source-acknowledged boundaries. Shutdown must flush prior trace rows through a bounded barrier.
- Diagnostics state export:
  - diagnostics should be able to export a coherent local snapshot of current app state, including roots, tool/model state, queue health, and major feature readiness,
  - the snapshot export should include both structured JSON and an operator-readable Markdown summary,
  - the snapshot should be readable both by operators and by support/LLM analysis workflows.
- Supply-chain and reproducibility requirements:
  - bundled dependency inputs must be tracked in a pinned manifest rather than scattered mutable constants,
  - mutable unpinned fallback installs must be disabled by default and only run through an explicit local operator/developer opt-in,
  - offline bundle hydration must verify payload size/hash when the bundle manifest provides them,
  - third-party source patches used by bundled packs must live in tested maintainable helpers rather than large inline patch scripts.
- Log rotation and retention (cap by size + age).
- Diagnostics must surface the derived-artifact retention policy so operators can distinguish working files, durable reports, and durable deliverables.
- Cache/history cleanup must be split from output-folder deletion, and custom or external output folders must require a separate explicit opt-in before deletion.
- Local config, override, and secret writes must be crash-safe and atomic rather than direct in-place truncation writes.
- The application database is SurrealDB (WP-0354): the app starts and owns a pinned SurrealDB 4.0.1 server on loopback, with its store in the app data folder. A new data folder is created directly on SurrealDB. A data folder with a SQLite database of schema 68 is migrated one way on first start and its SQLite files are retained under `sqlite_backup/`. An older data folder is refused with the instruction to open it once in VoxVulgi 0.1.207; no data is changed. Diagnostics shows the database folder.
- (retired by WP-0354: SQLite runtime removed) The bounded SQLite runtime (read-only admission, serialized FIFO writer admission, overload/cancellation/shutdown receipts, WAL health, passive checkpoint) no longer exists and has no replacement requirement.
- [VV-0338-POLICY-001] Subscription activity, library title hydration and localization summaries must preserve complete canonical results while avoiding unrelated job-payload scans and reader reservations spanning nested reads or filesystem work; retain the frozen reader limits and admission timeout. (WP-0354: the reader limits and admission timeout were SQLite runtime bounds and no longer exist.)

- [VV-0339-POLICY-001] Superseded by VV-0355-POLICY-001 and VV-0355-POLICY-003 (2026-11-27): the Chrome cookie-export connector, its file import and the Firefox browser connection were removed.
- [VV-0339-POLICY-002] Retired with the Chrome connector (VV-0355-POLICY-003, 2026-11-27).
- "Export diagnostics bundle" (logs + job metadata + redacted config).
- Recovery UX:
  - a **Safe Mode** startup path to open the app without auto-refresh or heavy background work (so users can export/manage data even when providers regress).

## 5) Phase 2 (Voice-preserving dubbing MVP)

### 5.1 Multi-speaker segmentation

- Speaker diarization (label Speaker 1/2/3...).
- Localization Studio must let the operator choose diarization speaker-count intent before labeling speakers: automatic detection, exact count, or a min/max range. That intent should flow through both direct diarization and full localization runs.
- UI to map speaker labels to:
  - a TTS voice (MVP-safe approach), or
  - a voice-preserved model (advanced).
- Operators must be able to save reusable voice templates for recurring speakers/series and re-apply them to later items through explicit speaker-slot mapping.
- Current reusable-voice support includes:
  - reusable cast packs for recurring show roles (`host`, `narrator`, `contestant`, `guest`, and custom roles via template labels),
  - multi-reference speaker cloning with backward-compatible single-reference fallback,
  - operator-reviewed auto-match suggestions from diarized speakers to saved template speakers or cast-pack roles,
  - per-speaker render-mode routing so clone and standard-TTS speakers can coexist in one item,
  - cross-episode voice memory profiles for recurring real speakers,
  - separate character libraries for reusable narrator/teaching voices.
- Voice backend strategy should now be a first-class operator-visible layer:
  - the shipped default is readiness-sensitive: use managed CosyVoice 2 when its complete offline pack is byte-verified, otherwise fall back to managed OpenVoice V2 + Kokoro,
  - Diagnostics and Localization Studio should expose a research-backed backend catalog covering managed and experimental candidates,
  - the app should distinguish backend families such as two-stage TTS + VC, direct zero-shot TTS, and conversion-only pipelines,
  - the app should support explicit local BYO backend adapters for stronger experimental OSS candidates without silently installing them.

### 5.2 Background preservation

- Separate vocals vs background (best-effort source separation).
- Generate English speech per segment and mix back with background.
- If a separated background stem is unavailable or separation fails, `Mix dub` should degrade gracefully by mixing against the source-media audio with explicit operator-visible fallback messaging instead of dead-ending the workflow.
- The shipped Localization Studio path should remain a staged cascade, not a direct speech-to-speech black box:
  - source media,
  - subtitle/ASR track,
  - translated English track,
  - speaker/reference state,
  - target speech generation,
  - optional voice-preserving conversion or experimental backend render,
  - background-aware mix,
  - MKV mux/export with selected audio and subtitle tracks embedded; historical MP4 previews remain readable but are never produced by new localization runs,
  - explicit review of outputs.
- The educational-core reusable-voice promise should remain simple even as advanced surfaces grow:
  - capture a reusable voice from the current speaker setup,
  - apply that reusable voice to a later translated item,
  - run the dubbed preview,
  - verify whether the result was actually voice-preserved or plain TTS fallback.
- Localization Studio should expose that basic promise as one obvious operator lane before the deeper reusable-asset surfaces:
  - a dedicated `Reusable Voice Basics` surface should let the operator choose a speaker, capture or apply source references, save reusable voice memory, apply saved reusable voice, and continue the dubbed preview without detouring through cast packs, character profiles, benchmark-default setup, or backend research surfaces first.
- The explicit `Start / continue localization run` action should advance automatically until the next real operator checkpoint.
  - If speaker labels are missing, it should queue diarization rather than jumping straight into dubbing.
  - If speaker labels exist but clone references are missing, it should first generate and attach source-media voice samples for those speakers.
  - It should pause at the speaker/reference stage only when source-sample extraction fails or a speaker still lacks a usable clone reference.
  - Localization Studio should also provide an assisted bridge out of that checkpoint by letting operators generate candidate speaker-reference bundles from the current source media after diarization, review/apply them, and then continue the staged run without manual file hunting.
- Direct speech-to-speech research systems may inform future R&D and benchmark lanes, but they should not replace the default shipped operator path until they meet the same packaging, inspectability, and operator-control standard as the staged cascade.
- Keyboard shortcuts for common Localization Studio actions:
  - Ctrl+Z / Ctrl+Shift+Z — undo/redo subtitle edits,
  - Ctrl+Enter — start/continue localization run,
  - Ctrl+Shift+E — export selected outputs,
  - Ctrl+Shift+R — refresh readiness,
  - Ctrl+1 through Ctrl+8 — select Captions, Translate, Speakers, Voice plan, Dub, Mix, Combine A/V, or Files in the master-detail editor (WP-0211 refinement of WP-0173's original fixed-section mapping),
  - visible shortcut reference in the master-detail workflow rail; non-undo shortcuts are disabled when typing in form fields.
- Sticky quick-actions bar: persistent bottom bar visible when an item is open, showing item title, run status (idle/running), and Run/Export/Open Outputs buttons at all scroll positions.
- Batch-on-import defaults remain configurable through Options/Diagnostics and compatible import flows. Localization-owned intake does not apply them implicitly: import remains idle until the operator reviews source language and run settings, then presses the explicit start action (WP-0199 supersedes WP-0174 on this surface).
- Provide mix controls:
  - ducking, loudness normalization, fade, noise reduction (optional).
- Current dubbing-quality controls:
  - per-speaker style presets,
  - pronunciation locks for names/places/glossary terms,
  - emotion/prosody controls with reusable presets,
  - hybrid mode where major speakers use cloning and minor/background speakers use standard TTS,
  - explicit subtitle-aware prosody toggles on speaker/template/profile data,
  - optional reference cleanup before cloning,
  - voice QC for reference and output quality.
- Cleanup and review integrity requirements:
  - when a speaker has multiple reference clips, cleanup must let the operator choose which reference to process,
  - applying a cleaned reference must preserve the broader reference set unless the operator explicitly narrows it,
  - cleanup history must remain separated per real speaker key and not collide because of sanitized labels alone.

### 5.3 Export

- Export:
  - dubbed audio track (WAV/AAC),
  - muxed MKV video with selected original/dubbed audio tracks and embedded subtitle tracks,
  - explicit subtitle-only SRT/VTT export when requested; routine video deliverables keep subtitles embedded instead of creating companion sidecars.
- Localization Studio must make the run contract explicit before work starts:
  - operators should be able to set options before the localization run begins,
  - the app should expose an explicit start action or an equally explicit pre-start review/confirm contract,
  - once started, each active item should expose stage-level progress rather than only a generic background queue presence.
- Localization output discoverability:
  - Localization Studio should expose a dedicated outputs browser or library view that groups source media, working artifacts, and exported deliverables for the current item,
  - operators should be able to open or reveal source video, working artifact folders, dubbed outputs, subtitle exports, and export folders from one obvious surface.
- Planned export/review additions:
  - A/B preview variants before committing to a final voice choice,
  - batch dubbing across item sets or seasons,
  - export stems (speech only, background only, final mix) and alternate dubbed versions.
- Backend-comparison additions:
  - Localization Studio should include a benchmark lab that ranks current outputs and variants for an item,
  - benchmark reports should explain timing fit, coverage, reference health, silence/clipping/noise issues, and similarity proxies,
  - backend selection changes should be evidence-driven through durable report artifacts instead of implicit replacement of the shipped default,
  - benchmark and recommendation outcomes should be promotable into an explicit item-scoped voice plan instead of living only as transient UI state,
  - operators should be able to run configured experimental BYO backends into standard VoxVulgi manifests for real side-by-side comparison,
  - reference bundles should be rankable and promotable so the app helps choose the best subset/order of multi-reference clips,
  - experimental backend runs should also support bounded item-set batches so one backend family can be evaluated across a representative series sample,
  - benchmark reports should keep durable compare history and exportable leaderboard snapshots instead of only the latest in-place report,
  - Diagnostics should provide backend-specific starter recipes for known OSS stacks rather than only blank BYO adapter forms,
  - benchmark winners should be promotable into reusable template and cast-pack defaults, not only the current item voice plan.

Current implementation status:

- Localization Studio surfaces batch dubbing, A/B speaker previews, export stems/alternates visibility, voice memory, character libraries, and reference cleanup controls.
- Localization Studio now also exposes a dedicated `Reusable Voice Basics` lane for choosing a speaker, capturing/applying references, saving reusable voice memory, applying saved reusable voice, and handing off directly into the localization run.
- Localization Studio now also generates goal-aware voice benchmark reports, stores them as durable JSON/Markdown artifacts, and surfaces the top-ranked candidates with explainable metric breakdowns.
- Localization Studio now also generates source-based speaker-reference candidate bundles after diarization and lets operators apply them directly into the current item voice plan as a bridge to a first real dubbed preview.
- Diagnostics now exposes a local-only BYO backend registry where operators can save, probe, and remove experimental backend adapters without bundling or auto-installing those stacks.
- Current implementation now also includes bounded batch experimental backend runs across one selected item set.
- Current implementation now also includes immutable benchmark compare history and leaderboard export artifacts for the current item/track/goal.
- Current implementation now also includes backend-specific starter recipes so Diagnostics can prefill stronger BYO adapter drafts for known OSS stacks.
- Current implementation exposes OpenVoice V2 + Kokoro and CosyVoice 2 as item-selectable managed dub backends, keeps their manifests separate for benchmark comparison, and resolves the managed default from verified pack readiness.
- Current implementation now also lets operators promote benchmark winners directly into the selected reusable voice template or cast pack and optionally seed later item voice plans from those saved defaults during apply.
- Export packs include speech stems and alternate dubbed variants when available.
- Voice-preserving runs must not be presented as successful cloned-voice results when conversion did not actually occur; clone-vs-fallback truth is part of the product contract, not an optional detail.
- Current implementation now surfaces clone-truth status directly in the main Localization Studio operator flow, including the item voice plan, localization run, outputs surfaces, and benchmark candidate cards, using explicit labels such as `clone preserved`, `partial fallback`, `plain TTS fallback`, and `standard TTS only`.
- Artifact-browser actions must remain variant-aware:
  - rerun, status, and log links for A/B/alternate artifacts must target the matching variant/track/container instead of falling back to the base artifact state,
  - unsupported artifact rows must not expose misleading rerun actions.
- Batch dubbing item selection must scale across the full library and must not silently truncate selected item sets.

## 6) Phase 3 (Power Features)

- "Smart tags" v2:
  - named entities (people/places/orgs),
  - topic clustering,
  - "find similar clips" via embeddings.
- Content-aware workflows:
  - batch processing rules ("auto-translate all new JA videos"),
  - watch folders,
  - scheduled tasks.
- Collaboration:
  - shared glossary,
  - subtitle review comments,
  - export reports.
- Advanced dubbing library features:
  - richer evaluation/QC heuristics,
  - stronger subtitle-aware prosody controls and future expressive hinting,
  - deeper reuse/reporting workflows on top of the now-implemented memory/character libraries,
  - a backend-catalog and recommendation system for voice cloning and dubbing,
  - explicit BYO adapter support for experimental local backends,
  - benchmark-driven promotion of future managed backends,
  - item-scoped backend plans that persist operator decisions,
  - ranked reference-bundle curation and promotion,
  - experimental backend execution against real subtitle tracks via explicit local adapters,
  - multi-item experimental render matrices for representative episode sets,
  - durable benchmark history and leaderboard export artifacts,
  - backend-specific starter-recipe workflows for known OSS adapter families,
  - reusable template/cast-pack backend defaults informed by benchmark promotion.

## 7) UX Principles

- Fast: UI never blocks on AI jobs (always queued with progress).
- Fast: queueing URL/subscription downloads must return quickly; heavy URL expansion/extraction runs in worker jobs, not on the UI thread.
- Parallel and safe: independent product tracks must continue making progress under unrelated backlogs, while shared provider gates pace work that reaches the same upstream service.
- Transparent: show what data is stored and where; easy cleanup.
- Editable: every AI output is reviewable and editable.
- Offline by default: no background network egress. Windows "full" installers bundle required local tools/models for Phase 1+2 and bootstrap them into app-data on first launch, so the core pipeline can run fully offline without manual pack installs.
- Safe defaults: no voice cloning by default.
- Voice and dubbing controls remain operator-directed; VoxVulgi should not add content-judgment or censorship workflows as part of these features.
- Discoverable: operator-critical controls must be visible in the workflow where they are needed rather than buried behind long scroll chains or hidden state gates.
- Plain language: all operator-facing labels use non-technical terminology; "Source language" not "ASR lang", "Voice samples" not "refs", "Saved voice" not "voice memory profile", "Clone status" not "dub truth", "Clean up" not "Flush", "Component status" not "Tool lifecycle model".
- Localization Studio must surface missing or repair-required voice-cloning readiness in-context before a dub starts. Setup/repair is explicitly operator-triggered, shows a manifest-owned size/time estimate for slim/dev or damaged installs, supports session-scoped “Set up later” with an obvious return action, and never silently starts a pack install. Public offline-full installs should normally bypass this gate because required bytes are already bundled and verified.
- Localization Studio should surface a workflow/readiness summary that makes current track readiness, runtime readiness, and the main backend/benchmark/QC/artifact sections obvious before the operator starts deeper dubbing steps.
- Localization Studio should not require a confusing bounce through Media Library just to understand current source, active run, or output state after import; the current item handoff and its output path should remain obvious inside Localization Studio.
- Localization Studio should use its first screen as a true operator dashboard: current item, recommended next action, and latest preview/deliverable path should be understandable at a glance before the operator scrolls or opens another window.
- Localization Studio should make the speaker-reference checkpoint survivable for first-run operators:
  - when the run pauses for missing references, the app should surface a direct path to generate or apply reference candidates from the current media,
  - the operator should not need to leave the current item flow just to build a first voice-cloned dub preview.
- Localization Studio should also make reusable-voice basics obvious before advanced reusable asset layers:
  - operators should be able to save a reusable voice from one item and apply it to a later item without first reasoning about cast packs, memory profiles, character profiles, benchmark defaults, or backend research surfaces.
- Generic startup/recovery messaging should remain available without visually displacing Localization Studio as the main feature surface once the app is usable; compact shell-status affordances should be the default, with larger recovery/detail panels reserved for Safe Mode, active failure, or explicit operator request.
- Ergonomic: dense archive/workflow panes should provide clear scrolling behavior and an explicit app-move affordance that does not conflict with text selection or scrollbar use.

## 8) Key UX Screens

- **Library**: grid/list, filters, collections, "import" CTA.
- **Item detail**:
  - player preview,
  - job history,
  - subtitles tabs (original, translated),
  - tags + notes.
- **Subtitle editor**:
  - timeline + segment table,
  - speaker labels,
  - dedicated `Reusable Voice Basics` lane for speaker -> reference -> save/apply reusable voice -> continue dub,
  - reusable voice-template save/apply for recurring speaker setups,
  - translation side-by-side,
  - QC warnings (too fast, too long),
  - in-context help system: (?) button on every section heading that expands a help panel showing "What this does", "When to use it", "Steps", and "Key terms"; persistent "Show all help" toggle for learning mode.
- **Jobs/Queue**: current work first, with separate `Now`, `Needs attention`, and `History` views; retry and cancel stay primary while logs, outputs, IDs, raw types/errors, and lineage live in focused detail paths. Developer-only test controls stay behind an advanced disclosure, and "Clean up old jobs and logs" remains separate from media/library deletion. Jobs/Queue must be a trustworthy recovery and inspection surface for failed, retried, bundled, and batched downloads: it shows original title, URL, video ID, job ID, batch ID, source/output paths, retry lineage, attempt history, canonical batch health, persisted product track, and safe next actions. Every failed status leads with a classified plain-language reason and required action; raw technical detail remains directly discoverable. Batch, status, and per-track totals come from backend canonical summaries, not visible/rendered row counts. Loading, query failure, no current work, held-provider state, and no job history are distinct states.
- Jobs/Queue must use one compact command row for queue state and primary actions. Per-track scheduler health and the shared YouTube pacing/auth gate belong in one secondary disclosure instead of an always-expanded status wall. Advanced controls must write the settings the scheduler actually consumes.
- Jobs/Queue must expose one backend-selected source/track filter for All, YouTube singles, subscriptions, Instagram, other video, Image Archive, and Localization. The selected value filters the canonical bounded query, not only the rendered rows. Subscription job rows retain their enqueue-time channel/playlist/page display identity across queued, running, failed, retried, and completed states.
- Jobs/Queue tables and expanded batch members must use panel-local scrolling plus bounded incremental rendering or virtualization. Canonical totals remain visible and explicitly distinct from the loaded/rendered window; expanding a large batch must not mount every member at once.
- Batch retry and repair must start as bounded background operations and return an attributable receipt immediately. Jobs remains navigable while canonical dry-run/retry/repair work executes, exposes running/completed/failed state, prevents duplicate concurrent work for the same batch and mode, and refreshes canonical Jobs truth after completion.
- The Video Archiver Single Videos surface must combine canonical active batch members with canonical completed history: every submitted member has a queued/running/held/failed/downloaded state, stable job identity, and truthful numeric or labeled indeterminate progress. Progress ticks must not trigger full history/library refreshes.
- All archive ingress paths must use one canonical media identity per source video. Existing present or active media is not enqueued again. Missing media, unreachable storage, and invalid sources are distinct states; missing-media repair offers verified relocation or explicit redownload, while a failed old URL offers replace-link/retry or explicit metadata-only removal. Single and subscription discovery associate with the same canonical item/file and retain all lineage.
- Queue reconciliation must inspect the full canonical queued YouTube set, group work by service plus media ID across every batch and track, cancel all queued work for media already present, and otherwise retain one deterministic queued keeper while canceling—not deleting—redundant attempts. Every source membership, batch association, and attempt record remains durable.
- Immediately before a queued direct YouTube job can start network or `yt-dlp` work, execution must revalidate canonical present/active/missing/unreachable state. Stale work suppressed by this gate must not start a downloader process, and its terminal record must explain the canonical reason.
- Every VoxVulgi-owned `yt-dlp` process and its inherited descendants must terminate when the owning desktop process exits normally or crashes; a downloader that cannot be bound to this lifecycle must be terminated immediately and reported as a launch failure.
- Operator-deleted media is a canonical lifecycle tombstone, not repairable missing media. Normal Video Archiver and Media Library projections exclude it; dedicated Deleted projections keep it discoverable. An All projection orders available rows before deleted rows. Delete and redownload actions operate on explicit stable item IDs and return per-item receipts.
- Playlist cleanup must retain a searchable history of removed videos and successful restores. Removing a downloaded file must disclose that it affects every source that shares that file. Removing a discovered video without a local file must still block downloads of that provider identity across VoxVulgi. Neither action edits upstream playlists. Only an explicit restore and redownload may allow the exact replacement attempt; a failed or canceled attempt leaves the block in place.
- Library maintenance must expose unified imported/current identity coverage, source memberships, duplicate candidates, keeper selection, quarantine state, and rollback through existing toolbar, drawer, table, and detail patterns without adding a new dashboard card.
- Progress UI must update through bounded active projections and stable keyed rows. Heavy history, archive statistics, and filesystem/storage checks run at separate cadences only for visible surfaces, with bounded NAS health states and no whole-page loading flash on progress ticks.
- **Diagnostics**: storage usage, logs export, version info, privacy settings, panel-switch latency, command overlap, database wait state, queue/identity-claim pressure, bounded NAS-stage timing, and host process-pressure evidence.
- **Diagnostics** should also surface a voice-backend catalog, backend readiness, and recommendation reasoning instead of only package versions.

### 8.0.1 Current top-level windows (implemented 2026-03-03)

- **Localization Studio**: first/default window, focused on subtitles + dubbing workflow.
- **Localization Studio** also keeps a lightweight ingest block in-context for local import and source language selection, even when the editor is already open.
- **Localization Studio** first-screen home should use the setup-first workbench for source, output choices, run controls, progress, successful outputs, and recent-item recovery. It must not restore the retired separate `Now / Next / Last Output` orientation cards.
- **Video Archiver**: local import + URL batch ingest + presets/templates + YouTube subscriptions/groups + imported archive reconciliation. Its only primary workflow selector is `Single videos`, `Subscriptions`, and `Other websites`; it must not add a competing page-wide Quick/Advanced mode. Destination/library state stays compact and always visible, while library administration, presets, migration, and rare controls use contextual disclosures beside the workflow they affect. The subscription surface is a master-detail manager with bounded incremental rendering or virtualization for both the source list and selected-source video lists. Canonical totals remain visible and explicitly distinct from the rendered window. Its downloaded-single-video history is a canonical paged backend projection; mapped subscription outputs and unclassified older items cannot leak into it through path conventions. The canonical page must render independently of the secondary full-library unclassified-legacy count; that exact count loads in the background and reports unavailable state without blocking navigation.
- **Instagram Archiver**: dedicated Instagram batch ingest workflow plus recurring archive targets. Quick/Advanced toggle (Quick shows batch + recent media; Advanced adds subscriptions).
- **Image Archive**: dedicated crawler-based image archive ingest workflow. Quick/Advanced toggle (Quick shows URL + output; Advanced adds Pinterest crawler and crawl settings).
- **Media Library**: renamed from ambiguous "Items"; browse imported media and hand off to Localization Studio. Includes search, source filter, type filter, sort, view mode, and group-by controls.
- **Jobs/Queue**: execution state + retry/cancel + logs and output reveal. The default view is current queued/running work; failed work needing action and terminal history are separate explicit views. A compact queue command row leads the page. One secondary scheduler-health disclosure contains canonical foreground YouTube, background YouTube, Instagram, other-video, Image Archive, and Localization totals plus shared YouTube gate state. One compact source/track filter replaces a second horizontal tab strip. Developer tools and real track tuning stay behind an advanced disclosure; per-job actions are grouped into a primary action plus detail/more path. Large batches remain locally scrollable and incrementally rendered, collapsed batch rows still expose title/link/source context, and latest-attempt state leads the display while historical failures remain available in attempt history.
- **Diagnostics**: non-blocking, section-by-section loading with explicit readiness states, recent local trace rows, and startup/tool-lifecycle visibility.
- Localization Studio artifact rows must receive typed runtime metadata from the bridge for rerun/status matching, rather than reconstructing artifact identity from filenames in the UI.

### 8.0.2 Workspace hardening state (implemented 2026-03-07)

- **Localization Studio** now includes the lightweight ingest block for local import/refresh plus ASR-language selection because this is the primary operator workflow.
- **Video Archiver** is the dedicated home for URL ingest, presets/templates, subscription groups, YouTube subscriptions, and imported archive reconciliation.
- **Imported archive reconciliation** indexes existing download folders in place and keeps ongoing subscription continuity state inside VoxVulgi-managed storage rather than the imported archive path. The 4K Video Downloader+ app-state importer was removed (WP-0354, operator decision 2026-11-25).
- The Library subscription surface should treat mapped output folders and continuity tracking as separate concepts: output overrides decide where media lands, while dedupe / "already downloaded" state is app-managed and may be seeded or merged from imported archive files.
- **Instagram Archiver** is the dedicated home for direct Instagram archive runs plus recurring archive targets.
- **Options** is the discoverable home for shared storage-root configuration and related global path behavior. Feature roots consolidated into a single table (Feature/Path/Status/Actions) instead of 4 separate cards. YouTube auth improved with help text and clear button.
- Operator decision 2026-10-03: the current WP-0266/WP-0267 browser-choice, three-step YouTube sign-in/verification/recovery wizard and advanced manual cookie fallback formally replace WP-0169's historical three authentication radio buttons. Preserve authentication selection/help intent; root consolidation and free-space requirements remain unchanged. (The wizard and the manual cookie fallback are superseded by VV-0355-POLICY-001 and VV-0355-POLICY-005, operator decision 2026-11-27; root consolidation and free-space requirements remain unchanged.)
- (superseded by VV-0355-POLICY-003, 2026-11-27) Browser-cookie auth, its Firefox default and Firefox-only automated credential validation were removed; no browser is launched, inspected or read for credentials.
- **Localization Studio** Workflow Map buttons grouped into 4 categories (Captions & Translation, Voice & Dubbing, Quality & Review, Advanced) instead of a flat button row.
- **Built-in visual debugger**: deterministic snapshot tool that captures the active worksurface to `governance/snapshots/` for AI orchestrators; supports subfolder and label for organized captures; triggered by Ctrl+Shift+S hotkey or `window.__voxVulgiRequestSnapshot()`.
- Canonical relocation through `library.relocate` requires the exact prior stored path and verified copied-file SHA256. It updates metadata only; preserve source media until independently verifying the new canonical path and bytes. (WP-0336)
- **Headless agent bridge**: localhost-only HTTP server that lets AI agents navigate pages (`POST /agent/navigate`), capture snapshots (`POST /agent/snapshot`), read state (`GET /agent/state`), and check health (`GET /agent/health`) without stealing window focus; port written to `agent_bridge_port.txt` in app data on startup.
- WP-0340 adds explicit Windows POST /agent/snapshot mode:viewport: asynchronous private WebView capture of the current viewport, without a remote-debug port, foreground activation, geometry changes or DOM rasterization fallback. It rejects scroll arguments, bounds one capture and PNG output, and reports busy/unsupported/timeout/errors. Omitted mode retains the legacy snapshot behavior; viewport output does not imply full-scroll coverage or successful hidden/minimized performance until artifact-bound proof.

## 8.1) Stabilization priorities for commercial readiness (2026-03-03)

### 8.1.1 Operator goals and needs

- Localization Studio (Dub/CC) must be the primary, first-visible workspace.
- Localization Studio should include the first ingest step needed to move directly into ASR and dubbing work.
- Navigation must be split into clear top-level windows for ingest/archive/localization work.
- Window switching, Diagnostics entry, and startup must stay responsive (no visible freezing).
- Jobs "Open outputs" actions must reliably open paths without ACL errors.
- Shared download/export roots must persist without temporary "missing folder" states.
- Operators should be able to reveal files or parent folders anywhere the app creates an output or artifact.
- Localization exports must be easy to find, with a predictable default folder map and direct open/reveal actions for both source files and generated deliverables.
- Localization Studio should open as a setup-first workbench: select or drop a source file, choose subtitle and dub target outputs, confirm the Options-linked output folder, optionally include a source copy, then use one Start/Stop control with visible percentage progress.
- When English dubbing is selected, Localization Studio must treat voice-cloning runtime setup as part of the Start workflow. If the local voice-cloning packages are missing, Start queues the one-time setup in plain operator language and the run continues automatically after setup succeeds; operators should not have to discover or manually install voice packs from Diagnostics.
- Successful Localization outputs should be listed as thumbnail rows with direct actions for source file, output folder, subtitle location, dub file, and job/working folder.
- Localization deliverable filenames should keep the source stem and add target markers such as `.source.<ext>` and `.dub-en.mkv`; explicit subtitle-only exports may use `.sub-en.srt` or `.sub-en.vtt` when requested.
- Generic cache/history cleanup must never silently remove Localization Studio deliverables, benchmark/report history, or custom output folders.
- Default preview/download video outputs must be MKV. No new managed single, subscription, provider, direct-HTTP, preview, or export video artifact may finalize as MP4.
- Default archive image outputs should prefer JPEG where practical.
- UX must be fast enough for daily production use before any commercial release.

### 8.1.2 Required top-level window model

- Localization Studio (Dub/CC) - default first-run window and main feature surface.
- Localization Studio ingest block - local import/refresh + source language selection in-context.
- Video Archiver - local ingest + URL ingest + presets/templates + playlist/subscription/folder-map flows.
- Instagram Archiver - dedicated archive workflow with recurring archive targets.
- Image Archive - dedicated archive workflow.
- Options - shared storage roots and global path behavior.
- Jobs/Queue - execution visibility + controls.
- Diagnostics - health/recovery tooling with non-blocking load.
- "Items" must be either clearly defined and renamed or merged into a clearer workspace label.

### 8.1.3 Performance and responsiveness budgets (target)

- Startup: app shell becomes interactable before heavyweight background initialization completes.
- Startup instrumentation: boot timeline markers must identify slow phases in logs/diagnostics.
- Startup UX: show visible loading progress instead of opaque background work.
- Window switching: no multi-second freezes during normal navigation.
- Diagnostics entry: render shell immediately and load sections incrementally with explicit readiness states.
- Heavy external CPU load: the app should degrade gracefully when other software is consuming CPU; long-running work must stay bounded, queued, resumable, and visibly in-progress rather than freezing the shell.
- Contention tolerance: avoid synchronous recompute/refetch/remount loops on pane changes, and keep operator-facing actions responsive even when background jobs or third-party tools are busy.

### 8.1.4 Reliability requirement: shared storage roots

- Global download/export root selection must be stable across startup, updates, and pane switches.
- Choosing a valid existing root must hydrate or index expected folder structure instead of flashing a missing-folder error.

### 8.1.5 Reliability requirement: output path opening

- Queue/Library/Diagnostics open-path actions must work for valid output/artifact paths.
- Blocked/invalid paths must return actionable errors with copy-path fallback.

### 8.1.6 Desktop shell ergonomics requirement

- Corner resizing must have an obvious reachable hitbox.
- Dragging the app should use an explicit shell move affordance or tightly bounded chrome handle so text selection and scrollbars still work inside content areas.
- The explicit move affordance and the minimize/maximize/close controls must stay grouped together in the top-right shell chrome rather than drifting into the content area or opposite side of the window.
- Frameless maximize/fullscreen behavior must align the actual usable native window bounds with the visible app surface; no invisible window region should block interaction with adjacent visible applications.
- Dense per-panel tables should keep their own scroll surface and should keep critical actions visible when horizontal scrolling is required.

### 8.1.7 Installer and uninstall clarity requirement

- Setup/maintenance UI must clearly present:
  - `Update`,
  - `Reinstall (keep preferences and options)`,
  - `Full reinstall`,
  - `Uninstall (keep preferences and options)`,
  - `Full uninstall`.
- `Update` keeps the current installation in place and preserves preferences/options.
- `Reinstall (keep preferences and options)` replaces all installer-managed program files within one CRC-checked installer process while preserving preferences/options; it must not leave continuation dependent on an old uninstaller process.
- `Full reinstall` replaces all installer-managed program files within one CRC-checked installer process and removes preferences/options before writing the replacement installation.
- `Uninstall (keep preferences and options)` removes installed program files only.
- `Full uninstall` removes installed program files plus preferences/options.
- For existing installs, show a short explainer page before maintenance choice so operators see one-line outcomes for each mode and understand the keep-vs-full distinction.
- Installer and uninstall copy must explicitly indicate that preferences/options live under `%APPDATA%\com.voxvulgi.voxvulgi` and are only removed by the full actions.
- Installer maintenance must write a durable phase log under `%LOCALAPPDATA%\voxvulgi_installer_logs\maintenance_latest.log`, and passive verification must be able to select each maintenance action deterministically without UI automation.
- [VV-INSTALL-SCOPE-001] A current-user installer must always install program files under `%LOCALAPPDATA%\VoxVulgi`; it must not inherit, accept, or restore a Program Files target from a legacy machine-wide registration, saved path, or `/D` command-line override.
- [VV-INSTALL-SCOPE-002] When a legacy HKLM VoxVulgi installation exists, the current-user installer must log its version/path as separate migration state, install the current-user application independently, preserve `%APPDATA%\com.voxvulgi.voxvulgi`, and never present an unwritable Program Files overwrite as a valid maintenance action.
- [VV-VERSION-001] Building, repairing, retrying, testing, or packaging a desktop or offline installer must retain the already-assigned product version and must not modify the release changelog.
- [VV-VERSION-002] A semantic-version change is a separate product-release decision that requires explicit operator direction; build and packaging entrypoints must never calculate or apply one automatically.
- [VV-VERSION-003] A release-changelog entry may be added only for an operator-designated release after the exact artifact has passed its required proof gates; failed or intermediate attempts are recorded in build logs or the active work packet, not as releases.

### 8.1.8 Batteries-included installer payload requirement (operator decision 2026-07-31)

- The public/default installer must include every model and dependency required by the complete default localization pipeline: ASR model(s), translation path, diarization pack, source-separation pack, TTS and voice-conversion models with their populated runtime caches (including the Hugging Face cache), portable Python with all pinned wheels, FFmpeg/ffprobe, and every other runtime tool the default path touches.
- First run must be able to complete the full default localization workflow (import -> captions -> translate -> dub -> export) fully offline with zero network downloads.
- Readiness surfaces must never depend on first-run network access for the default path; "ready" must mean the required bytes are already on disk and verified.
- Users may swap models and backends later through in-app surfaces (backend catalog, BYO adapters, model management); swapping is optional and never required for the default experience.
- Non-technical users are the primary persona: no terminal steps, no pip or dependency repair, and no manual model placement may ever be required for the default path.
- Slim or developer installers without the full payload may exist for development purposes only and must not be the public download default.
- Installer size is explicitly not a constraint (operator decision 2026-07-31): the audience is PC users who download videos and are assumed to have disk space for models; do not trade model quality or completeness for payload size.
- Windows distribution architecture (operator correction 2026-08-30): each public full-offline release/update is one UDF ISO named `VoxVulgi_<version>_x64_offline_full.iso` with one root `Install_VoxVulgi.exe`. The installer consumes an explicit already-built core and an already-qualified reusable runtime; packaging must not build, download, install, repair, warm up, upgrade, or mutate either input. Creating/retrying the ISO is not a desktop build and does not change the semantic version or build changelog.
- Windows installer privilege contract (operator correction 2026-08-25): both the Inno root wrapper and embedded NSIS core are current-user `asInvoker` installers. The root wrapper uses `PrivilegesRequired=lowest`; the core uses Tauri `installMode=currentUser`; neither layer may request UAC at startup or after payload extraction. The build must inspect the core PE manifest and reject `requireAdministrator` or `highestAvailable`. Custom self-elevation, a per-machine core, and any elevation prompt are release-blocking defects.
- The public ISO must not require companion `.bin` slices, manual archive extraction, terminal commands, Python/pip setup, or network downloads. Qualified dependency components are content-addressed non-solid archives produced independently from packaging and reused unchanged when their source identity and qualification receipt match.
- The updater carries all dependencies too (operator decision 2026-08-18, delivery shape updated 2026-08-21): the same single-ISO full-offline artifact is used for an existing install and carries the complete dependency payload for its app version. An update must never require network downloads, terminal steps, or manual model/dependency repair to return the default path to a ready state.
- Running the full-offline installer over an existing install performs `Update` maintenance semantics (see 8.1.7): databases, preferences, options, library metadata, secrets, logs, and operator configuration under `%APPDATA%\com.voxvulgi.voxvulgi` are preserved. Replaceable tools, models, Hugging Face cache, voice backends, and Python runtimes live in immutable generations under `%LOCALAPPDATA%\com.voxvulgi.voxvulgi\runtime`; installation verifies a new generation before atomically selecting it and retains the previous selection for rollback. Only explicit full actions remove durable user data.
- The all-dependencies contract includes the desktop shell's WebView2 runtime: the public installer must not depend on a network bootstrapper on machines without WebView2. `tauri.conf.json` must keep `bundle.windows.webviewInstallMode.type = "offlineInstaller"` so the NSIS core embeds the runtime instead of using the network bootstrapper.
- Installer diagnostics and performance are product requirements: every run emits durable latest/timestamped logs on success, failure, or cancellation, covering input identities, archive reuse, extraction/verification/activation, core handoff, expected and observed versions/paths, rollback, failure reason, and terminal outcome. The wrapper fails closed when the core or selected runtime manifest/generation is not proven. Full clean-profile offline install remains a target of at most 30 minutes on the documented reference local-SSD machine; archive microbenchmarks cannot replace that exact-ISO gate.
- Managed-runtime resolution is strict: after a hash-bound `current.json` selects a generation, required dependencies resolve only inside that generation. Missing, incompatible, corrupt, or out-of-root components produce explicit not-ready diagnostics and must not fall back to the repo, current directory, system `PATH`, an operator Python override, automatic downloads, or runtime repair.
- Runtime provenance is visible in the existing Diagnostics surface and agent state without a new card: user-data root, runtime root, runtime mode, generation ID, manifest hash/status, compatibility, and fallback policy.
- Installer, qualification, performance, and app-boundary tests must use explicit disposable roots and must refuse the operator's production APPDATA/LocalAppData roots and aliases.
- This supersedes any earlier treatment of bundled wheels or bundled model weights as optional additions; backlog items WP-0237 (bundle wheels in installer) and WP-0238 (bundled model weights) are elevated from optional to spec-required direction.

### 8.1.9 Minimum-hardware contract and degradation tiers (operator decision 2026-08-01)

- The app must define, detect, and state two runtime tiers for the localization pipeline rather than failing or silently degrading:
  - **Full-quality tier (recommended)**: consumer GPU in the ~8 GB VRAM class (CUDA) plus 32 GB system RAM. Runs the full default stack including GPU ASR, the default LLM translation preset, and neural voice cloning.
  - **CPU-only tier (supported fallback)**: whisper.cpp ASR, a small GGUF translation preset, CPU-capable voice cloning, and CPU separation. Reduced speed and quality are expected and must be stated plainly, not hidden.
- The active tier must be detected at runtime and surfaced in operator language on the Localization Studio and Diagnostics surfaces, including which stages are running in degraded mode and why.
- A missing or unusable GPU must never produce a hard failure on the default path; it must select the CPU tier and say so.
- Every bundled default must have a CPU-tier counterpart in the payload so the CPU tier is also fully offline and requires no downloads.
- Stage backends must be swappable per PRODUCT_SPEC 8.1.8; tier selection sets defaults only and never removes operator choice.

### 8.2 Archiver reliability, provider expansion, and library workspace requirements (operator decision 2026-08-09)

- Panel navigation and job startup must remain responsive against the operator's six-figure library/job history and NAS-backed media roots. UI entry must not synchronously wait for NAS file probes, archive-file recounts, queue-wide aggregation, or full-history title repair.
- Diagnostics must correlate a reported slowdown across UI interaction, frontend long task, Tauri/IPC queue wait, command phase, database query/row work, NAS probe, child-process launch, WebView2 renderer, and host-resource pressure using one incident/span identifier.
- Busy/locked evidence may name active internal database candidates but must label all unproven ownership `external_or_unknown`; it must never infer a lock holder from elapsed time alone.
- Internal traces must use bounded rotation and retention. Long-lived diagnostic learning belongs in compact aggregates; an unbounded JSONL trace is not an acceptable history store.
- Diagnostics must provide bounded normal and incident-capture modes, including operator actions to arm capture for the next job start or panel switch. `vvwatch` remains the sibling out-of-process evidence path and must correlate with the same incident identifiers where practical.
- The bundled downloader runtime must be current, hash-pinned, offline-bundled, and security-reviewed before authenticated provider work ships. Version/capability changes create a new observation epoch rather than silently mixing unlike behavior.
- YouTube protection uses a deterministic, inspectable two-mode controller (normal, cooldown) over operator-set YouTube lane pacing (`youtube_single`, `youtube_recurring`); lane values are authoritative and are never merged with a preset floor or overlaid by a stricter runtime value. WP-0321 S4 (operator authorized 2026-09-23) replaced the prior corroborated cautious/conservative/hold ladder with this two-mode design.
- One classified YouTube block (429, or a bot-check page that is not a saved-cookie rejection) is sufficient to enter cooldown for the sign-in identity; the block is shared across downloads and subscription checks (stored once per identity). Authentication, PO-token/capability, network, storage, and content-unavailable failures are distinct and never drive cooldown.
- Automatic protection must expose current mode, cooldown attempt count, next test-download time, the first-wait/longest-wait cooldown settings, and manual `Retry now` / `Return to normal` actions. Raw outcome retention is bounded; durable rollups and transition history may grow over time.
- YouTube PO-token provider capability is a separate readiness state from pacing. A missing/failed PO-token capability must not be misrepresented as a bandwidth or concurrency problem.
- Canonical provider metadata is keyed by service plus media ID and records remote title, uploader/channel, source URL, published time, thumbnail reference, provider/runtime version, provenance, and observation time independently from job attempts and filename-derived library titles.
- [WP0340-METADATA-DISCOVERY-001] Flat enumeration validates all discovery metadata before persistence and yields writer admission between bounded atomic chunks. A later failure may retain completed discovery chunks but must report failure without returning successful enumeration entries or publishing refresh success; the public metadata batch API remains atomic for its entire input.
- Display-title precedence is operator override, canonical remote title, imported/file title, then a stable provider/ID fallback. Missing, placeholder, or encoding-damaged titles may be repaired, but operator-authored titles must never be overwritten automatically.
- Structured downloader output must be parsed through an explicit UTF-8/JSON contract rather than delimiter parsing that can corrupt multilingual titles.
- Options must provide module-scoped subnavigation for General, Localization Studio, Video Archiver, Instagram Archiver, TikTok Archiver, Image Archive, Media Library, Jobs/Queue, and Diagnostics. Narrow layouts use a compact accessible selector/rail rather than overflowing horizontal tabs.
- One typed settings registry must identify each setting's owning module, type, validation, default, persisted value, effective value, temporary policy overlay, reset behavior, and diagnostic test path. Existing persisted keys remain compatible unless a governed migration says otherwise.
- YouTube, Instagram, and TikTok subscription managers must share one accessible, bounded master-detail workspace while preserving provider-specific capabilities. Search, status, group, sort, refresh, last result, next check, queued/running state, and hold reason stay visible without placing optional group management before the source list.
- Instagram Archiver must support working single-post/reel ingest and recurring profile archive behavior through a provider adapter. The app must persist last attempt, last success, classified failure, provider/runtime version, cursor/checkpoint, next retry, and hold reason; repeated upstream/auth failures must not loop indefinitely.
- TikTok Archiver must support single-video ingest and recurring profile/channel downloads with canonical TikTok IDs, durable incremental state, provider-specific session/settings, dedupe, job lineage, and the shared subscription workspace. YouTube pacing thresholds must not be copied to TikTok without provider evidence.
- Media Library remains the canonical product name and must integrate YouTube, Instagram, TikTok, Image Archive, Localization, and local/imported media without splitting imported and current items into different product libraries.
- Media Library primary tabs are All, Videos, Images, Audio, and Favorites. Provider, availability, lifecycle, source/subscription, date, and sort are compact dropdown filters applied by the backend to the canonical full set before pagination.
- Favorites are additive metadata keyed by canonical library item ID. Missing, unreachable, deleted, or moved media must not silently remove favorite state or source metadata.
- Media Library search covers canonical remote title, operator/file title, uploader/channel, provider ID, source URL/reference, and tags through an indexed full-set query. Search, counts, selection, and bulk actions must never operate only on the rendered page unless explicitly labeled `loaded`.
- During a query change, previous results may remain visible for reference while selection and actions wait for the current query. Only a confirmed empty result displays zero. A result whose display title does not contain the query should identify the canonical field that matched when known.
- Media Library is list-first with an optional bounded grid view, one compact toolbar, saved views where implemented, and a detail drawer for paths/provenance/activity. New card stacks are forbidden; large paths and technical provenance do not dominate the primary row.
- Saved views preserve search, filters, sort, and layout. The detail drawer exposes file preview and supported actions for the selected item while retaining the result list position. File availability is the last non-invalidated check, separate from deletion status, and browsing does not probe storage.

## 9) Top 20 ROI backlog (next additions)

Current direction keeps baseline values intact; these are explicitly deferred/planned features.

Note (2026-04-08): WP-0161 through WP-0182 move several ROI items from backlog to implementation:
- ROI-12 (Batch processing rules): batch-on-import toggles surfaced in Localization Studio home (WP-0174).
- ROI-16 (Derived output browser): exists; sticky quick-actions bar improves discoverability (WP-0178).
- Undo/redo (WP-0175), drag-and-drop import (WP-0176), keyboard shortcuts (WP-0173), and in-context help system (WP-0172) now implemented.
- Remaining ROI items below are still deferred/planned.

ROI-01. One-click Phase 2 Packs installer UI (no consent gate), progress, and disk impact estimates.  
ROI-02. Portable Python distribution option so system Python is not required.  
ROI-03. Neural TTS baseline (commercial-friendly default) to replace system TTS preview.  
ROI-04. Voice-preserving dubbing backend (OpenVoice/CosyVoice) with per-speaker mapping UI.  
ROI-05. Single-pass audio mixer (replace iterative overlay) with ducking + loudness normalization.  
ROI-06. Speaker label UI for rename/merge/split and propagation across tracks.  
ROI-07. In-app audio preview player for stems/dub outputs with A/B comparison.  
ROI-08. Timing-fit tools for dub outputs (time-stretch alignment to segment windows).  
ROI-09. Subtitle-to-dub QC report (CPS/line length, timing mismatch, overlaps, untranslated coverage).  
ROI-10. Optional vocal cleanup (noise reduction and de-reverb) as an explicit-install pipeline option.  
ROI-11. Mux options: keep original audio as extra track, container choice, language metadata tags.  
ROI-12. Batch processing rules on import (auto ASR/auto translate/auto dub preview).  
ROI-13. Better separation backend option when license/model fit is favorable.  
ROI-14. Better diarization backend option (BYO gated models) for power users, off by default.  
ROI-15. Pack/model integrity with pinned versions and hash verification for reproducible installs.  
ROI-16. Derived output browser showing per-item artifacts timeline, reveal/open log, rerun.  
ROI-17. Export pack (audio + subtitles + muxed video + provenance manifest) as a single zip.  
ROI-18. Performance tiering (CPU baseline vs GPU) with recommended settings and runtime checks.  
ROI-19. Crash-safe resumable external steps with checkpoint and clear resume behavior.  
ROI-20. Licensing/attribution report for all installed packs and models.
ROI-21. Safe Mode startup (no auto-refresh; minimal background work; export-first recovery).  
ROI-22. Thumbnail disk cache + Library virtualization + bounded cache eviction (LRU).  
ROI-23. Subscription groups/tags + failure backoff so large subscription sets remain manageable.  
ROI-24. Output folder/file templates + reusable downloader presets (“Smart Mode”-like).  
ROI-25. Migration hardening: scan existing download folders to seed dedupe archives + optional index-only library import.

## 10) Locked-in answers (from operator)

1) Platform: cross-platform.
2) AI runtime: local-first by default; optional cloud providers only with explicit user opt-in and clear disclosure.
3) Primary differentiator: voice-preserving dubbing (multi-speaker) + background preservation, focused on Korean/Japanese -> English.
4) Include downloading for educational use.

## WP-0230b voice-package transfer progress

- [VV-0230B-PRODUCT-001] Diagnostics and the existing first-run voice-package setup consume the same real pip/model transfer feed, showing readable downloaded size, known total, measured speed and remaining-current-transfer ETA.
- [VV-0230B-PRODUCT-002] Unknown totals remain indeterminate; unsupported measurement, stale rate and missing telemetry are explicit. Cache reuse, preparation and transfer completion must not invent download progress or declare installation complete.
- [VV-0230B-PRODUCT-003] Preserve canonical installation status, original job/attempt/step identity, supported-plan counts, previous history and existing installation/recovery workflows; introduce no new setup route or card.

## WP-0317 user manual and quiet agent operation

Options includes a searchable User manual covering normal workflows, quiet startup, navigation, visual inspection, semantic interactions, backend tools, availability, failures and recovery. The app publishes the same catalog through its localhost bridge. Agents use product-owned controls without raising windows or simulating desktop input. Exact download restart preserves records and destination choices, applies current pacing, and reports replacement lineage for independent verification. Computer Use remains a last resort requiring operator authorization.

## WP-0318 Jobs and archivers operator workflow

Jobs and all archivers use a shared title-first activity list with canonical paging, running attempts first, clear waiting/failed/finished states, per-attempt actions and expandable live activity. Scheduler configuration, grouped history and maintenance remain available on demand. Transfer progress uses reported bytes and remains indeterminate without a known total; transfer completion is distinct from saved-output completion. Downloaders publish available titles before transfer ends. Existing subscriptions and media are preserved. Image Archive must explicitly disclose that recurring image subscriptions are unavailable until a real implementation exists. Localization Studio is outside this redesign.

## Archive quality and subscription recovery (WP-0319)

- [VV-0319-POLICY-001] Managed video downloads use best available container-neutral video/audio without saved codec or resolution caps; new, queued and retried jobs use the same execution policy.
- [VV-0319-POLICY-002] MKV outputs embed available original-language and English subtitles, preferring authored captions and using automatic/source-provided English translations when needed; report missing tracks and preserve truthful language/title metadata.
- [VV-0319-POLICY-003] Preserve bounded selection/warning receipts; reject incomplete YouTube progressive-only fallback and missing selected tracks before publication. Show actual resolution and caption outcome.
- [VV-0319-POLICY-004] The exact subscription path template dot means no extra grouping; parent traversal/rooted templates remain invalid. Recovery covers the canonical eligible failed set, preserving originals, destinations and replacement lineage.

- [VV-0319-POLICY-005] Explicit `--agent-background` startup uses production data and normal background work with a minimized nonactivated window; isolated `--agent-headless` remains separate and the flags are mutually exclusive.
- [VV-0319-POLICY-006] Atomic video publication supports extended-length Windows and UNC paths while refusing to replace existing destinations.
- [VV-0319-POLICY-007] Quality/subtitle selection before transfer is preparation, never reported as final media muxing.

- [VV-0319-POLICY-008] An explicit controlled retry may advance the current download cooldown probe no earlier than five minutes after the latest outcome; retain cooldown mode, exclusive canary lease, pacing, quality validation and history, and never clear other holds. Expose the same action in Options and the authenticated agent command catalog.

- [VV-0319-POLICY-009] YouTube automatic translated captions receive a minimum 60-second subtitle-request wait; do not apply this additional wait to selections containing only original/manual captions. Preserve the configured browser session and original failure instead of silently retrying anonymously. (VV-0355-POLICY-002, 2026-11-27: the configured session is the saved sign-in-window session; no browser session exists.)

- [VV-0320-POLICY-001] Video, Instagram, and TikTok archivers expose two pacing lanes with separate Options values: single item and recurring subscription, each carrying wait-between-downloads, a random extra wait (jitter), request delay, fragment concurrency, and an optional bandwidth cap. YouTube lane values (`youtube_single`, `youtube_recurring`) are authoritative: they are never merged with a preset floor or overridden by a runtime overlay. Image archive and Localization Studio remain single-lane. (WP-0321 S4, operator authorized 2026-09-23, superseding the prior floor-merge wording.)
- [VV-0320-POLICY-002] One YouTube block (429, or a bot-check page that is not a saved-cookie rejection) enters cooldown for the sign-in identity; the cooldown is shared by downloads and subscription checks (one block state per identity, not per operation or lane). The first wait doubles after each failed automatic test download up to the longest wait; a successful test or manual return-to-normal resets the escalation to normal. (WP-0321 S4, operator authorized 2026-09-23, superseding the prior per-operation cautious/conservative/hold ladder.)
- [VV-0320-POLICY-003] Wherever queued work is shown as waiting, the Video Archiver and Jobs surfaces must show the gate state, its plain reason, the next automatic attempt time, the cooldown attempt number, and the `Retry now` and `Return to normal` actions; "waiting for the scheduler" without a reason is not acceptable. (WP-0321 S4: drop "hold" as a gate state — the gate is ready, waiting, or held by a named reason under the two-mode design.)
- [VV-0320-POLICY-004] Diagnostics must render unprobed state as "checking…", never as "not installed" or "not ready"; tool probes are time-bounded and cached, and Refresh re-probes.
- [VV-0320-POLICY-005] A downloader timeout is classified `download_stalled`, distinct from network failures, and the raw last error message is visible next to the classified label.
- [VV-0320-POLICY-006] Finished job history is purgeable backup-first (dry-run preview, database backup before the first delete, rows before files, localization jobs and queued/running rows excluded) and may be pruned automatically by a `terminal_job_retention_days` setting that is off by default (0) and opt-in through Options; when enabled, the first automatic run happens no earlier than 24 h after app start and never at startup. Subscriptions, library rows, and archive tracking are never touched by history purges.

- [VV-0321-POLICY-001] A direct video download keeps one durable job row per downloaded video/target for the life of that video's download history. Retrying or re-queueing that same video reopens the existing row in place (same job id, `attempt_no` increments) instead of inserting a new job row; the last five attempts are kept as bounded history for inspection. Other job types (localization, refresh, import, image) are unchanged and keep insert-and-link retry semantics with `retry_of_job_id`/`retry_replacement_job_id`. (WP-0321 S6, operator authorized 2026-09-23.)

- [VV-0340-POLICY-STARTUP-STORAGE-001] Startup paints its responsive bootstrap before probing legacy UI preference storage, preserves the stored desktop font scale before mounting the main app, and must measure any remaining synchronous storage task rather than claim it was eliminated by deferral.

- [VV-0340-SPEC-PREFLIGHT-BATCH-001] Subscription checks use bounded cancellation-aware preflight chunks, preserve legacy identity and existing media decisions, and stop at the next admission boundary during shutdown without reporting partial enumeration as a completed check.
