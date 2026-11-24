---
file_id: wp-0351-download-worker-status-audit
file_kind: work-packet-refinement
updated_at: 2026-11-12
---

# Download worker status audit

<topic id="authority" wp="WP-0351">

Audit the behavior behind the five stored job states before porting download workers on a disposable backup. Keep provider decisions, file evidence and retry history distinct. Source status is part of the operator contract, along with the reason and next action. [Automatic archive retry policy](../../spec/PRODUCT_SPEC.md) · [Retry design](../../spec/TECHNICAL_DESIGN.md) · [Held trial contract](WP-0350_SURREALDB_COPY_TRIAL_v1.json)

</topic>

<topic id="claim-and-hold" wp="WP-0351">

| Cause | Existing behavior to preserve | Source |
| --- | --- | --- |
| Known active, saved, invalid, excluded, duplicate input or operator-deleted | One disposition per input. Prior identity and relevant active job are retained. Excluded and deleted media require explicit restoration. | jobs.rs enqueue preflight, playlist_exclusions.rs |
| Paused, recurring pause, exact selected starts, stale selection | Paused work waits. Selected grants bind original ID, attempt and order. A stale grant cannot authorize a newer attempt. Eligibility is rechecked before claiming. | jobs.rs selected dispatch and claim |
| YouTube helper unavailable, sign-in or browser/profile hold, cooldown, pacing or canary | Show the specific queue hold before the claim and consume no download attempt. The relevant capability and next eligibility remain visible. | jobs.rs YouTube launch gates, youtubeGateText.ts |
| Subscription parent unfinished or recurring track occupied | Child waits. Track admission and priority are independent from the eventual media outcome. | jobs.rs dispatch filters and track capacities |
| NAS or destination temporarily unavailable | Queue the same ID and attempt with the destination reason and 15-second eligibility. Preserve the chosen destination and use the storage wait path outside media retry budget. | jobs.rs destination wait, download_destination.rs |
| Database admission timeout, maintenance or write contention | Qualifying video/YouTube refresh requeues the same attempt within the app-busy budget of five. Existing SQLite classifier includes lock/timeouts and omits read_admission_overloaded. Explicit Surreal conflicts require a bounded database transaction retry and canonical readback before repeating work. | jobs.rs app-busy handling, SurrealDB transactions |

</topic>

<topic id="transfer-outcomes" wp="WP-0351">

| Cause | Existing behavior to preserve | Source |
| --- | --- | --- |
| Valid media completed | Publish a validated MKV with source video, audio and available subtitle tracks. Persist item, source ownership and attempt lineage, then terminal success. A repeated publication can reuse a verified existing artifact. | jobs.rs download execution, library.rs lineage |
| Verified transient transfer for the exact requested media | Archive the failed attempt and queue the same job at attempt +1, after 30 seconds then 120 seconds. Store and show cause, deadline, and exhaustion. Remove only the old attempt's selected grant. | jobs.rs requeue_verified_media_failure_conn, media_retry_evidence.rs |
| Missing/gone, invalid URL or content, login/challenge/private, rate limit, bad format, tool/disk failure, redirect without exact evidence | Record the available reason. These outcomes do not qualify for positive-evidence automatic media retry. Separate provider or storage policies may apply. | media_retry_evidence.rs, jobs.rs |
| Already saved, operator-deleted, excluded, other active owner, canceled or stale receipt | Suppress unsafe repeats. Neither late completion nor a stale attempt may replace current canonical state. | jobs.rs retry admission, playlist_exclusions.rs |
| Operator cancellation or owned process shutdown/crash | Cancellation ends the selected attempt and revokes its grant. Interrupted download recovery queues the original ID and attempt with original priority. Localization and certain imports fail visibly instead. | jobs.rs cancel, orphan recovery and shutdown |
| Completed image crawl with failures or skipped members | Clean success, partial success with failed/saved counts and reason, or source failure when no page could be crawled. Image members have independent dispositions for downloaded, duplicate, excluded/deleted, keyword or profile skip, failed and waiting. | image_batch.rs, jobs.rs image execution, downloadActivity.ts |
| Verified transient exact image resource | Retry only the failed member, twice after 30 and 120 seconds, within the original job. Persist its ledger through restart, keep already saved images, and respect pause/deletion/cancel before each attempt. | image_batch.rs, image_library.rs, image_retry.sql |

</topic>

<topic id="recurring-sources" wp="WP-0351">

| Cause | Existing behavior to preserve | Source |
| --- | --- | --- |
| Refresh already satisfied by equivalent successful work | Resolve the older request without executing it again. Preserve success lineage. | refresh_requests.rs |
| Complete subscription refresh | Persist provider identity, cursor, canonical members and child queue receipts. Keep undated or unsafe-to-publish candidates held. | jobs.rs provider refresh, provider_index.rs |
| Incomplete provider index | Fail refresh and hold source. Do not publish a partial child list. The Instagram success recorder can store a capability warning, but the active index path rejects capability errors before it calls that recorder. | jobs.rs Instagram indexing and refresh outcome |
| Instagram challenge/auth or TikTok private/session/device API | Hold the source until remediation. Provider rate/IP limits use 60 minutes. Network uses 15 minutes. Extractor failures use 30 minutes and hold on the third. Unknown uses 15 minutes and holds on the third. Source/storage/local-tool failures can hold without timed reattempt. | jobs.rs provider failure classifier and hold policy |
| Recurring image partial completion | Job completion can be partial while recurring source records error and backoff. Clean completion clears the source error. | image_recurring.rs, jobs.rs |

</topic>

<topic id="research-and-proof" wp="WP-0351">

Reuse the existing direct HTTP streaming, media verification and MKV remux code with storage-independent callbacks. Reuse the image crawler and its existing acquisition boundary for native per-member history. Keep SurrealDB authoritative for claims, status, attempts, source ownership and media publication records. Whole-transaction conflicts can be retried with a bound. Network, tool and filesystem operations stay outside those transactions. The prior copy trial verified loopback SurrealKV durability and portable SQLite rollback. [SurrealDB transaction behavior](https://surrealdb.com/docs/learn/querying/concepts-and-guides/transactions) · [FFmpeg media probing](https://ffmpeg.org/ffprobe.html)

Only explicitly enrolled test jobs may execute from the copy. Capture status transitions, output bytes, MKV streams, library record and retry history independently. Use an owned loopback media server for deterministic interruption and terminal errors. Keep writes and outputs below the disposable profile and NAS access read-only. Provider gates are never bypassed to make a test pass.

</topic>
