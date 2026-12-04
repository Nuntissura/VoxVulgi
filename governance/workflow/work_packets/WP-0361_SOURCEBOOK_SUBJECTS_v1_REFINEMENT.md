---
file_id: wp-0361-sourcebook-subjects-refinement
file_kind: refinement
updated_at: 2026-12-04
---

<topic id="scope" wp="WP-0361">

# Scope

Packet 5 of Sourcebook (plan `governance/research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md`, delivery table row 5: "Subjects, linked subscriptions, per-book hide | 12 fixture items give 12 rows; member only when named; spike 8 | Needs 3"). Thin order 0, 1, 2, 3, 8, 4, 5, 9, 6, 7: this packet follows WP-0360 and comes before WP-0365 (job 0007 pictures) and WP-0362 (calendar). It reruns gate G3 for every journaled kind, the new subject kinds included, and is the first of packets 5, 12 and 14 that prove the operator's subscription rows byte-identical.

Operator request: "start packet 5" (relayed by the lead, 2026-12-04), within "All defaults" (O1) and O2 to O5.

What the packet does (contract `WP-0361_SOURCEBOOK_SUBJECTS_v1.json`):

- First, the host split: engine-free host code (save sequence, run table, command table, album key placement) moves into `voxvulgi_sourcebook`, proven on its own before anything else is built (A01).
- The new crate `voxvulgi_subjects` for the packet-5 records (A02).
- Subjects: person, group, brand or other; ordered names with a "Use to find her in titles" switch; a begin date shown only; members (persons in groups); notes; rename, merge and delete with Undo (A05 to A07, A19).
- Sources: the operator's YouTube, Instagram, TikTok and image subscriptions linked read-only by service and profile link; the same channel subscribed twice is one source (A08, A09).
- Books: which library items belong to which subject, kept as rows and filled by a sync from the archiver's own records; a group's items enter a member's book only when the title names her (A10, A11, A17).
- Upload dates and spike 8; undated items show their download date (A12, A13).
- Hide from this book (A14).
- The Subjects tab, the subject page, the link drawer, the Subject filter, "Everything from this source", Who and From in the viewer (A16, A27, A28).
- Journal kinds, repair, Check now, restore and vv for every new kind; G3 rerun; the rollback check (A04, A20 to A25, A33).

Non-goals: events, the calendar, placement by upload date and "by date" marks (packet 6); colours and walks (7, 12); agent proposals (15); public sites and owner-marked image sources (12); dates read from titles (counted by spike 8 for packet 6); face recognition; membership dates, former members, sub-units; subjects on the Media Library or archiver pages (Milestone 3 A); any engine file; any write to a subscription, membership, archiver or library row; any download or refresh; Undo after a restart; any age computation or age filter.

Invariants: the operator's subscription lists, playlists and library metadata are read, never written (CLAUDE.md user data preservation; VV-0356-POLICY-035, VV-0364-POLICY-010); nothing is deleted (unlink, leaving a book, removing a member and deleting a subject keep rows); database-first startup and shutdown order (VV-STARTUP-001 to 004, VV-DBRUNTIME-005); version 0.2.1 and `BUILD_CHANGELOG.md` unchanged; no drive letter in product code; no subject name, profile link or title in any file or folder name; nothing committed until the operator asks; the operator's standing rule binds every microtask.

How it relates to the project: books are what the calendar (packet 6) places on events and what the colours (packet 7) measure; the sources defined here are the sources packet 7 colours and packet 12 joins with public sites; `upload_at_ms` and spike 8 feed packet 6's placement rule; the subject kinds join the restore that packet 9 relies on before any hash-named picture (G3).

</topic>

<topic id="current-state" wp="WP-0361">

# Current state (read 2026-12-04, `main` at daa133e, working tree clean)

## Crates (product/crates, src lines including inline tests)

- `voxvulgi_sourcebook_host` 4,694 of the 4,700 allowed (`voxvulgi_kernel/tests/workspace_rules.rs:18`): `collections.rs` 669, `journal_service.rs` 576, `gallery.rs` 500, `save.rs` 432, `lib.rs` 346, `runs.rs` 326, `items.rs` 280, `schema.rs` 278, `registry.rs` 258 (`DESCRIPTORS` at `:14-66`). Engine names appear only in `gallery.rs`, `journal_service.rs`, `lib.rs`, `port_ext.rs`, `register.rs` and `schema.rs`; `save.rs`, the run table of `runs.rs`, the descriptor table and the album key functions of `collections.rs` use only the store port, the journal and the planners, so they can move.
- `voxvulgi_sourcebook` 3,069; `voxvulgi_restore` 3,160; `voxvulgi_journal` 3,194; `voxvulgi_annotations` 3,132; `voxvulgi_kernel` 1,441; `vv` 377; `voxvulgi_tiles` 1,775; `voxvulgi_handoff` 825.
- `EntryKind` has 8 value kinds (`voxvulgi_kernel/src/journal_entry.rs`); a WP-0364 test pins the count (`:144`). Unknown wire names fail to decode today.
- `annotations::identity_key` is `pub(crate)` (`plan.rs:101`); notes have `target_kind 'item'` only (`notes.rs:83`).
- Earlier tests that pin counts: registry reads 12 and listed 24 (`registry.rs:222-223`); bridge writes 12 (`src-tauri/src/surreal_desktop_bridge.rs:1391`); `store_gallery.rs:125` and `store_notes_hide.rs:97` pin row and `item.get` shapes; restore `report.rs` KINDS and TAG_KINDS.

## Engine facts (read-only)

- Members of a subscription: `media_source_membership` rows by `source_subscription_id`, joined to `type::record('media_source_identity', service + '__' + media_id).library_item_id` (`surreal_desktop_library.rs:68-73`, the Media Library's own subscription scope); index `idx_vv_playlist_subscription (source_subscription_id, source_kind)` (`surreal_desktop_bootstrap.rs:73`). Spike 2 found migrated subscription ids stored as uuid values, which a plain string comparison misses.
- Upload dates: `media_provider_metadata.published_at_ms` (service, media_id) and `provider_subscription_item.published_at_ms` (service, subscription_id, media_id); indexes `:82`, `:87`. No table of the v68 schema holds a description (`surreal_desktop_bootstrap_fixture/empty_sqlite_v68.json`, checked column by column).
- Subscription identity: `youtube_subscription_source_identity` (`subscriptions.rs:1025-1099`): playlist id; handle (ASCII-lowercased), channel id, c or user; section videos, shorts, streams, playlists or featured; query minus si, feature, app, utm_*. The engine treats equal identities as one known source (`surreal_desktop_subscriptions.rs:248-277`); the live duplicates (http and https rows) predate that rule. `youtube_subscription` carries no channel id; `instagram_subscription` and `tiktok_subscription` carry `canonical_profile_id`.
- Public read functions: `desktop_youtube_subscriptions`, `desktop_instagram_subscriptions`, `desktop_tiktok_subscriptions`, `desktop_image_subscriptions` (`surreal_desktop_subscriptions.rs:224-717`).
- Image subscriptions write `provider_subscription_item` and `media_source_membership` too (`surreal_trial_images.rs:35-44`).

## Spike 2 evidence (`wp_runs/WP-0356/spike_02/`)

13 YouTube subscriptions for Summer or ODD YOUTH (413 YouTube, 1 Instagram, 0 TikTok, 0 image subscriptions live). Member items 79 to 1,291; dated members from metadata: 388 of 1,291, 143 of 867, 0 of 321. Duplicates: `@ODD_YOUTH/shorts` and `/videos` each twice (http and https), `@은찡-summer/videos` twice. `provider_items_in_library` is 0 or 8 where `library_associations` is in the hundreds, so `provider_subscription_item.library_item_id` is not the way to library items; the identity record is.

## Shell and frontend

- Sourcebook shows one tab "Gallery" (`SourcebookPage.tsx:54-55`); `SB_IDS` in `galleryModel.ts:15`.
- The WP-0360 viewer facts block has a height limit and its own scroll (D1); popovers are placed against the frame (D2).

## Asset repository (read-only)

`D:/Projects/LLM projects/.assets/assets`: local `codex/handpick` at 388f29fb; `git fetch origin` on 2026-12-04 moved `origin/codex/handpick` to 93fcc0d5 (not pulled; read-only). The create-assets bootstrap was not run by the contract author. Searched by behaviour (person, subject, artist, alias, member, channel link, identity, owner): hsscrap `identity.rs` (`normalize_url`, `resolve_identity`), rss provider parsers (YouTube handle and channel, Instagram username lowercase, TikTok username lowercase), rss "account source library and group membership reducers". No asset owns a subject or person model, alias matching or a subscription-to-person link; the profile-link function follows the engine's own rule (which differs from hsscrap's case-keeping URL identity), so no asset is adopted and the bootstrap is not needed for this packet. The profile-link and title-match functions are candidates to promote to an asset when a second app needs them.

</topic>

<topic id="research" wp="WP-0361">

# Research basis

## Sources checked

| Area | Source | What it says, as used here |
|---|---|---|
| Person and group model | [MusicBrainz: Artist](https://musicbrainz.org/doc/Artist) | Types Person, Group, Orchestra, Choir, Character, Other; name, sort name, aliases, disambiguation comment; begin and end dates mean birth and death for a person, formation and dissolution for a group. Taken: kinds person, group, brand, other; begin date shown only; disambiguation by group in lists. |
| Aliases | [MusicBrainz: Aliases](https://musicbrainz.org/doc/Aliases) | Any number of aliases with sort name, locale, type (artist name, legal name, search hint), begin and end; a search matches an alias. Taken: ordered names, all searchable; the per-name "match" switch plays the role of a search-hint choice; locales and types left out (not needed for one operator). |
| Membership | [MusicBrainz: member of band](https://musicbrainz.org/relationship/5be4c609-9afa-4ea0-910b-12ffb71e3821) | Person to group, with start and end dates, original and additional attributes, one relationship per period. Taken: one link row per person and group; dates, roles and former members left out (non-goal). |
| Membership | [Wikidata P463 member of](https://www.wikidata.org/wiki/Property:P463) | Subject to organisation or musical group, qualifiers start time, end time, role. Same shape as above; nothing on sub-units. |
| K-pop schema | [kpopnet.json type definitions](https://raw.githubusercontent.com/kpopnet/kpopnet.json/master/kpopnet.d.ts) (source level) | Idol: name, name_original, real_name, real_name_original, name_alias, birth_date, debut_date, groups; Group: name, name_original, name_alias, members [{idol_id, current, roles}], parent_id for sub-units. Taken: one ordered name list covers stage name, Hangul name and real name; members by link; `current`, roles and parent_id left out. |
| K-pop data | [dbkpop-derived analyses](https://rstudio-pubs-static.s3.amazonaws.com/840674_b698b39149a44a7eb788bdc1df7b8786.html), [KPopIdols dataset docs](https://rdrr.io/cran/SouthKoreAPIs/man/KPopIdols_tbl_df.html) | Stage name, full name, Korean name, Korean stage name, birth date, group, other group. Confirms several names per idol in two scripts. Search-result level only. |
| Photo managers: people | [Immich facial recognition](https://docs.immich.app/features/facial-recognition) | Person = face cluster; name, feature photo, hide, birth date (shows age per photo), merge. Taken: merge and hide; no faces; no age shown (O2). |
| Photo managers: people | [PhotoPrism people](https://docs.photoprism.app/user-guide/organize/people/) | Names on face clusters; rename applies everywhere; Hidden removes a person from the list but keeps photos visible. Taken: rename everywhere; hide keeps the item elsewhere (Hide from this book). |
| Photo managers: people | [digiKam tagging and face tags](https://userbase.kde.org/Digikam/Tutorials/Tagging_and_Face_Tags) | People tags can be put on a whole picture without a face region; rename applies to all files. Taken: membership without regions. |
| Media servers | [Jellyfin NFO metadata](https://jellyfin.org/docs/general/server/metadata/nfo/) | actor, director, writer, credits tags, several per item; sortname. Taken: people as names attached to items; not adopted further (page has no field detail). |
| External accounts | [MusicBrainz URL relationships style](https://musicbrainz.org/doc/Style/Relationships/URLs) | Link the most appropriate entity (a group's homepage is not a member's); standardised URL forms; a dead URL is marked ended, not deleted. Taken: a source links to the subject it belongs to; "Not found in your subscriptions" instead of removal; normalised profile links. |
| YouTube | [YouTube handles help](https://support.google.com/youtube/answer/11585688) | Handles are unique, one per channel, become youtube.com/@handle, are not case-sensitive, can be changed or reclaimed; legacy custom URLs keep working. Taken: handle folded to lowercase; a changed handle means a new link (no channel id in VoxVulgi's rows). |
| Instagram | [Search: Instagram username change](https://later.com/blog/instagram-usernames/) and results listed in the contract research run (Fortune, Bustle, Tom's Guide) | The profile URL changes with the username; the old name is held about 14 days; nothing found on the internal user id. Taken: canonical_profile_id (from VoxVulgi's own rows) as the rename-proof key when present. Search-result level. |
| TikTok | [Search: TikTok username change](https://www.alphr.com/how-to-change-your-username-on-tiktok/) and results (Business Insider, Android Authority) | One username change every 30 days; the profile link changes; usernames are Latin letters, digits, underscores and periods. Taken: lowercase username; canonical_profile_id when present. Search-result level. |
| Word boundaries | [UAX #29 Text Segmentation](https://www.unicode.org/reports/tr29/) | Default word rules keep letters together; Han and Hiragana break everywhere; splitting Korean particles such as 는 and 에 needs a dictionary; Thai, Chinese and Japanese need dictionaries. Taken: whole-word matching only at the edges of spaced-script letters; Hangul and other unspaced scripts match anywhere. |
| Unicode | [W3C String Matching](https://www.w3.org/International/charmod-norm/), WP-0360 decision tag-names | NFC, canonical caseless fold, no compatibility folding. Reused unchanged for names and titles. |
| Asset: URL identity | `.assets/assets/hsscrap/crates/hsscrap/src/identity.rs` (origin/codex/handpick) | `normalize_url`: lowercase scheme and host, default port dropped, percent escapes uppercased, path case kept; `resolve_identity` refuses conflicting matches. Taken: the image-subscription link rule; not adopted as a dependency (path case, owner model, E21). |
| Asset: providers | `.assets/assets/rss/crates/rss-provider-youtube/src/public.rs`, `rss-provider-instagram/src/public.rs`, `rss-provider-tiktok/src/public.rs` | YouTube targets channel id, handle (percent-decoded), video; Instagram username ASCII-lowercased, profile and reels distinct; TikTok `@username` lowercased. Taken: the same distinctions; reels kept apart. |
| Engine | `subscriptions.rs:1025-1099`, `surreal_desktop_library.rs:68-73`, `surreal_trial_images.rs:35-44`, the v68 fixture | Decisions sources-and-links, archiver-reads, upload-dates-and-spike-8. |
| Read-only integration | the repo's own rules (CLAUDE.md user data preservation, VV-0356-POLICY-035, VV-0364-POLICY-010) and the WP-0360 engine-reader tests | Read another component's tables only through its public read functions or SELECTs; prove it with source tests and before/after row hashes. No external source was needed beyond the repo's own pattern. |

Read depth (2026-12-04): fetched and read in full or large part: MusicBrainz Artist, Aliases, member-of relationship and URL style pages; Wikidata P463; Immich and PhotoPrism people pages; digiKam tagging tutorial; YouTube handles help; UAX #29 (relevant sections); kpopnet.json type definitions (source). Search-result extracts only: dbkpop-derived datasets, Instagram and TikTok username changes, Jellyfin NFO (the page lacks field detail). Repo code and asset sources were read directly.

Blocked or thin: the digiKam documentation page `docs.digikam.org/en/main_window/people_view.html` answered 404 (the KDE userbase tutorial was used instead); the kpopnet npm page answered 403 (the GitHub type file was used instead). Nothing found states whether Instagram's internal user id survives a rename (canonical_profile_id is used as VoxVulgi stores it, without a claim about Instagram). Not confirmed by any source: SurrealDB 4.0.1's planner for the book index with three equality fields and an ORDER BY (proven by EXPLAIN in MT-04, fallback open decision 5); whether the engine's own subscription scope finds uuid-typed membership rows (MEMBERS_SQL reads both forms; spike 8 records both counts); the coverage of upload dates (spike 8).

## Patterns taken

- One name list per subject covering stage, original-script and real names (MusicBrainz aliases, kpopnet fields).
- Membership as a link record per person and group, detached rather than deleted (MusicBrainz relationships, WP-0360 link rows).
- A source belongs to the entity it is about; a group's account is not a member's (MusicBrainz URL style), with items reaching a member only when named (plan F8).
- Hiding a person-level association without hiding the item elsewhere (PhotoPrism hidden people).
- Provider-specific profile keys: lowercase handles and usernames, distinct reels and tabs (YouTube help, rss parsers, the engine's own identity rule).
- Whole-word matching only where words are separated by spaces (UAX #29).

## Rejected options

- Subjects in `voxvulgi_sourcebook` (passes 5,000 lines) or in `voxvulgi_annotations`.
- One source per subscription id (plan loser; breaks restore and duplicates).
- The channel as key regardless of tab (shorts and videos are different archives).
- Books computed live on every view; subjects as an array on `sb_item`.
- Plain substring title matching; whole-word matching for every script; a dictionary segmenter.
- The whole group channel in every member's book (round_3 wireframe sentence, replaced by F8).
- Membership dates, roles, sub-units, former members (not needed for the member rule).
- Reading the archiver through SQL writes or engine edits; adopting hsscrap's identity crate.
- Title dates in this packet (packet 6, with spike 8's count).
- Raising the host size limit instead of splitting.

## Selected approach

The contract's decisions `split-first`, `skeleton-first`, `crates`, `subject-model`, `names-and-matching`, `members`, `sources-and-links`, `archiver-reads`, `book-items`, `sync`, `upload-dates-and-spike-8`, `hide-from-this-book`, `journal-kinds`, `repair`, `retire-and-undo`, `restore`, `vv`, `gallery-filters`, `bulk-book`, `schema`, `ui`, `manual`, `fixtures`, `rollback-check` and `memory-gate`.

## Validation plan

MT-01's before-and-after test logs and moved-code diff prove the split; pure unit tests per crate with fakes (MT-02: kernel, annotations, journal, vv, voxvulgi_subjects; MT-03: voxvulgi_sourcebook, voxvulgi_restore); host store tests on the pinned in-memory server with engine-shaped seeds, including the spike-2 mirror scale test, EXPLAIN of the book page, row hashes of every archiver table and agreement with the engine's own identity rule (MT-04); jsdom tests including 800x600 layout (MT-05); spike 8 on a read-only copy of the live database (operator question 1); then the governed core build and hidden-app proofs P01 to P16 on isolated profiles A, B, C, D, S, safe and rollback with seeded archiver fixtures F1, G1 and S1, independent set checks, the G3 drill for all 16 kinds plus subject notes, and name and token scans (MT-06).

</topic>

<topic id="red-team" wp="WP-0361">

# Red team

| Risk | Failure scenario | Minimum control |
|---|---|---|
| Subscription rows changed | A sync, unlink, restore or merge writes a subscription or membership row; the operator's archive is damaged | Reads only through public engine read functions and SELECTs; source tests (no write statement names an archiver table; engine call list); row hashes before and after every write step on hidden profiles and in store tests (A15) |
| Linking triggers downloads | Linking queues a refresh and the provider blocks the home connection | No queue or refresh call anywhere in this packet; the engine call list is read-only (A15); manual sentence |
| Host split breaks behaviour | A moved function changes visibility or a constant; an earlier proof silently changes | Cut and paste only; moved-code diff; same test names and results before and after (A01) |
| Host grows back | Wiring passes the limit again in packet 6 | Limit lowered to 4,400; engine-free subject code lives in voxvulgi_subjects; packet 6 starts its own crate (A02) |
| voxvulgi_sourcebook near its limit | The moved code plus filters reach 4,500 lines | Subject plans live in voxvulgi_subjects; size report; split rule stated for packet 6 (A02) |
| Duplicate subscriptions double items | `@ODD_YOUTH/shorts` http and https both counted | One source per profile link; book rows keyed by subject and item; F1 duplicate test (A10, A17) |
| Uuid-typed subscription ids | Members read with a string id find nothing (spike 2) | MEMBERS_SQL binds both forms; spike 8 compares with spike 2's counts (A13, A17) |
| Engine identity drift | Sourcebook's profile link disagrees with the engine's own idea of one subscription | Rule mirrors `youtube_subscription_source_identity`; 30 URL pairs checked against the engine's public lookup on the pinned server (A08) |
| Wrong items in a member's book | "Summer" matches "summertime" or a song title; Hangul names miss particles | Boundary rule by script; table test; per-name match switch; Hide from this book (A05, A11, A14) |
| Missed items | A title names her only in the description | Descriptions are not stored; manual says only titles count; Add to book (A11, A29) |
| Handle or username change | A renamed account no longer matches; the book empties | A missing subscription changes no book rows (operator question 2); canonical_profile_id keeps Instagram and TikTok renames linked (A10) |
| Instagram stories in a book | Stories enter despite VV-0356-POLICY-016 | Stated gap (open decision 6); manual sentence |
| Sync too slow or freezes | 13 sources and 5,966 members on every book open | Incremental diff; at most once per 10 minutes on open; background run; chunks under 250 ms; 60 s first sync, 3 s no-change budgets; window-live proof (A17, A31) |
| Sync writes on every open | Unchanged books add journal lines | Writes only differences; second sync 0 lines (A10, A17) |
| Paging repeats or skips | Many items with the same upload instant | Keyset cursor with item_id ties; 1,050 equal-date rows test (A16; WP-0360 D9 lesson) |
| Book page slow | 4.0.1 scans sb_book_item | EXPLAIN proof; 150 ms budget; fallback by the lead (A16, open decision 5) |
| Repair misses a field | Like WP-0364 D1: a new field not read back, lines voided at restart | Field read-back test per kind; restart after every action (A20) |
| Restore maps wrong | Two "Summer" subjects; or a fresh profile's subscription ids differ | Unique-fold mapping, ambiguous counted; sources by profile link; drill with other subscription ids (A22, A23) |
| Restore doubles rows | Rerun makes a second subject | Mapping by id after the first restore; second restore 0 rows and 0 lines (A23) |
| Rollback refuses the journal | The WP-0360 build meets unknown kinds and stops | Rollback check records the old build's behaviour; start must not fail; Unknown kinds tolerated from this packet on (A33, A04) |
| Viewer or drawer cut at 800x600 | Like WP-0360 D1 and D2 | Layout tests at 800x600 and 1280x800; drawer measured against the frame; hidden snapshots judged (A28) |
| Frontend reads an answer the backend never sends | Like the WP-0360 D9 follow-up ({run_id} answers) | Every answer shape in interface.commands; a contract test checks every field the UI reads exists there (A28) |
| Names leak into files | A subject name or profile link in a file or folder name | Names live in rows only; name scan (A36) |
| Age used somewhere | Begin date turned into an age or a filter | Begin date shown only; source test that no age is computed; manual sentence (O2) |
| Spike 8 touches the live store | The copy is taken while VoxVulgi runs, or the server opens the live folder | App-not-running check; robocopy without /MIR; server only on the copy; listings before and after identical; copy kept (A13) |
| Seed script hits the live profile | A fixture seed writes the operator's store | The script refuses any path under %APPDATA%\com.voxvulgi.voxvulgi; listing identical (A36) |
| Builds while the operator games | Out-of-commit memory distorts timings (WP-0360 first run) | Memory gate 24 GB free commit before every heavy step; timed proofs not started while it fails (decision memory-gate) |
| Compile collisions | Two agents run cargo together | Foreign compiler check and wait; -j 4; warm cache |
| Version drift | A build bumps the version | `-ExpectedVersion 0.2.1`, hashes before and after (A35) |
| Proof deletes something | Unlink implemented as DELETE; a copy cleaned up | Source tests; standing rule; copies kept for the lead (A15, A36) |
| Another agent's edits | Other packets edit the same files | Precondition git status; stop and report (A38) |

</topic>

<topic id="open-decisions" wp="WP-0361">

# Open decisions (defaults used by the contract until the lead or operator says otherwise)

1. **Operator question 1: spike 8 on a copy of the live database.** About 4.1 GB copied to D: while VoxVulgi is closed, read-only, kept afterwards. Default: yes, the next time VoxVulgi is closed. If no: spike 8 on test data only, A13 open, packet 6 decides without real numbers.
2. **Operator question 2: a linked subscription disappears.** Default: the book keeps its items and the subject page shows "Not found in your subscriptions"; Unlink takes them out. Alternative: take them out at the next update.
3. **Undo after a restart.** Default: not offered.
4. **Limits.** 1,000 subjects, 32 names, 64 characters, 50 members, 64 sources, 50,000 items per book, 2,000 groups in the link list, chunks of 200. Default: keep until a live measurement.
5. **Book index fallback.** Only if EXPLAIN shows a table scan: index (subject_id, book_when_ms) with the two flags checked per row.
6. **Instagram stories.** Default: every member item is taken until the archiver's records can tell stories apart (follow-up).
7. **Repo authority text.** Default: none.

</topic>
