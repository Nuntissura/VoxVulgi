---
file_id: wp-0352-surrealdb-providers
file_kind: refinement
updated_at: 2026-11-12
---

<topic id="scope" wp="WP-0352">

Port YouTube, Instagram and TikTok downloads and subscription refreshes in the disposable SurrealDB application. Retain the WP-0351 status audit and the provider, canonical identity and queue contracts in the Technical Design. Validate real downloads and exact retry history on the immutable SQLite backup imported into a new SurrealKV profile. The installed app and live library, queue, settings, browser sessions and NAS writes are outside this scope.

</topic>

<topic id="research" wp="WP-0352">

The production adapters in jobs.rs own yt-dlp controls, YouTube protected runtime admission, the pinned Instaloader enumerator and TikTok exact embed resolution. Reuse their provider and output validation with database-independent cancellation. Keep queue, attempt, membership and publication in SurrealDB. The yt-dlp upstream CLI documents exact single and full-source JSON modes plus MKV remuxing. Instaloader documents public and authenticated session limits. SurrealDB 4 documents snapshot isolation and whole-transaction conflict retry. Do not shell out to a second job store, accept a limited index as complete, or treat provider error text alone as evidence for exact media transfer retries.

- [yt-dlp CLI](https://github.com/yt-dlp/yt-dlp/blob/master/README.md)
- [Instaloader usage](https://instaloader.github.io/basic-usage.html)
- [SurrealDB transaction isolation](https://surrealdb.com/docs/learn/querying/concepts-and-guides/transactions)

</topic>

<topic id="tiktok-instagram-follow-up" wp="WP-0352">

Compare the pinned TikTok and Instagram runtimes with current upstream releases against the previously failing public routes. The older TikTok extractor has a documented failure matching the trial, and Instaloader 4.16 includes fixes for logged-out post listing. Prove any runtime change with real media bytes, a complete profile refresh and a fresh canonical read from an isolated SurrealKV copy. Reuse exact attempt history and allow an explicit retry of an already enrolled TikTok or Instagram job while retaining its worker ticket and scope. A provider refusal is never treated as evidence of a verified media interruption. Keep the live application, browser sessions and all live storage outside the run.

- [yt-dlp extractor failure and release fix](https://github.com/yt-dlp/yt-dlp/issues/17403)
- [Instaloader 4.16 release](https://github.com/instaloader/instaloader/releases/tag/v4.16)

</topic>

<topic id="red-team" wp="WP-0352">

Require an explicit trial ticket for every runnable job and an explicit enrollment for each recurring source. Recheck exact attempt and claim nonce before child or media publication. Keep incomplete and blocked sources visible. Deduplicate against copied canonical identities, memberships and YouTube removals. Store unsigned canonical source URLs, hold undated media where required, and keep provider work outside the database transaction. Verify with independent SurrealDB reads, output inspection, interruption and app restart. Record any public provider refusal with the exact phase and reason.

</topic>

<topic id="authenticated-reels-follow-up" wp="WP-0352">

The public Instagram reels tab returned 12 entries and a next-page cursor for the reproduced profile. The signed-in Instaloader iterator owns the normal continuation. Its exhaustion can also signal a repeated or empty page, so check the provider's terminal page before publishing a full refresh. Keep the public fallback bounded to evidence from its public response.

Reuse the copy's existing explicit Instagram session input and require Instaloader to confirm login. Give the TikTok trial worker a copy-local session input and scope cookies to TikTok. Pass a disposable cookie jar to yt-dlp because the tool writes it back. Keep a failed authenticated request out of anonymous download paths. Use fresh enrollments inside the isolated database and leave copied browser-backed subscriptions alone.

The operator selected public profiles for this run and deferred browser plugin reuse. Verify public downloads, refreshes, exact retries and fail-closed handling of a missing session. Read canonical refreshes, jobs and attempt history from the copy and inspect actual media outputs. A later authenticated run must prove access with a provider-confirmed identity or an access-gated fixture.

- [Instaloader reels iterator](https://instaloader.github.io/module/structures.html#instaloader.Profile.get_reels)
- [Instaloader 4.16 pagination source](https://github.com/instaloader/instaloader/blob/v4.16/instaloader/nodeiterator.py)
- [Instaloader login check](https://instaloader.github.io/module/instaloader.html#instaloader.Instaloader.test_login)
- [yt-dlp cookie file behavior](https://github.com/yt-dlp/yt-dlp#filesystem-options)

</topic>

<topic id="tiktok-subtitle-locale" wp="WP-0352">

The exact failed TikTok clip selected an `eng-US` subtitle. Pinned yt-dlp embeds the track with only `eng`, which the MKV validator correctly rejects. On the failed clip, independent FFmpeg stream copy preserved the full source tag and all three stream hashes. Repair this in the managed TikTok download attempt, before publication. Require unambiguous evidence tying the source subtitle to the track and retain strict verification for missing, different or ambiguous tracks. Preserve the remaining streams and metadata.

Retry the existing failed job on the same SurrealKV copy and require a new successful attempt with both earlier failures retained. Read the canonical job, output lineage and priority grants independently. Use ffprobe to verify the exact locale and fully decode the published MKV.

- [Pinned subtitle embedding](https://github.com/yt-dlp/yt-dlp/blob/2026.10.26/yt_dlp/postprocessor/ffmpeg.py#L583-L589)
- [Pinned language conversion](https://github.com/yt-dlp/yt-dlp/blob/2026.10.26/yt_dlp/utils/_utils.py#L3566-L3569)
- [FFmpeg stream copy](https://ffmpeg.org/ffmpeg.html#Streamcopy)

</topic>
