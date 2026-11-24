---
file_id: VV-DIAG-20261020-REPORT
file_kind: diagnostic_report
updated_at: 2026-10-21
---

<topic id="scope-and-evidence" status="recorded">

# Download freezes: causes and remaining unknowns

The initial investigation was diagnosis only, following the operator's correction to find and record causes before deciding fixes. No product changes, builds, retries, NAS changes or stops of existing application/helper processes were performed. Owned diagnostic children were contained and cleaned up. Three read-only subagents examined helper startup, database/localization contention, and NAS/finalization.

The live bridge identifies process **431688**, version **0.1.206**. [Machine-readable findings](2026-10-20_download_freeze_causes.json) preserve fifteen stable finding IDs, source anchors, operator intent and unresolved proof. [Selected runtime evidence](2026-10-20_download_freeze_evidence.json) preserves canonical job reads and diagnostic events. The initial investigation did not change WP-0340. The subsequently authorized repair result is recorded below; the wider packet remains IN_PROGRESS.

The evidence establishes several application-level causes of delay and coupling. It does **not** yet identify the underlying Windows component responsible for local filesystem waits or the precise failed helper-startup flight.

</topic>

<topic id="confirmed-findings" status="recorded">

## What is established

| Finding | Evidence and consequence |
|---|---|
| **VV-FREEZE-001 — helper startup deadline excludes preparation** | Single jobs `316df7d4` and `20ebc027` started around 16:05 and failed at 16:11:21 and 16:12:29. Their error reports a 60-second localhost readiness timeout. Source takes a shared lifecycle lock and performs verification/probes **before** starting that clock. Total job elapsed time is therefore not limited to 60 seconds. The precise failure inside the health probe is discarded. |
| **VV-FREEZE-002 — expensive shared helper dependency** | Single downloads and subscription work converge on the same serialized helper lifecycle. The normal path computes fresh Node/npm/file identity more than once before healthy-child reuse. Live counters exceeded 8,000 forced-fresh requests; recent recomputations reached 12 seconds. This creates cross-lane contention. **Qualification:** valid seven-day receipts can skip full-tree byte hashing; they still require metadata inspection. It is incorrect to claim every download rehashes every runtime byte. |
| **VV-FREEZE-003 — native local database waits** | Download preflight reached **19.241 seconds**; queue/status reads reached **11.829 seconds**. One database operation spent **11.552 seconds in xRead**; one checkpoint spent **12.145 seconds in xSync**. The database is in local APPDATA, not on the NAS. Later reads showed an idle runtime and a 0ms checkpoint, so this is intermittent. |
| **VV-FREEZE-004 — size-sensitive library scans** | For an unlinked/new YouTube identity, preflight can walk the source-URL index broadly before enqueue. Import can perform another legacy search. A limit of 50 matching candidates does not limit rows scanned when no match exists. Existing independent WP-0340 evidence measured a preflight read of **51.1MB logical bytes / 12,499 read callbacks / 8.029 seconds**. This amplifies the impact of slow storage. |
| **VV-FREEZE-005 — lane budgets do not isolate shared resources** | The six YouTube/Instagram/TikTok single/recurring tracks already exist. They share one FIFO database writer, four read executors and a sequential dispatch loop. YouTube additionally shares helper/auth/pacing state. A checkpoint cycle older than 10 seconds can refuse new writes across lanes; the observed 12-second sync crosses that threshold. An actual refused request still needs exact receipt correlation. |
| **VV-FREEZE-006 — destination handling differs by path** | Without an explicit output override, a failed configured-root check can select a local fallback. Explicit paths behave differently and may reach ordinary unbounded filesystem calls when no alias matches. Recognized destination failures reuse a five-attempt retry path, then fail. Existing-media storage deferral exists, but it is not a universal new-destination waiting gate. Instagram/TikTok refresh jobs also do not share all YouTube refresh recovery handling. This differs from the operator's requested durable wait/resume behavior. |
| **VV-FREEZE-007 — completion stalls after download** | Recurring job `6eafc025` logged a validated published MKV at `1792505293943`, then remained running at 70% and emitted a stall warning 619 seconds later. **Correction after further inspection:** persisting 70% is followed by a synchronous subscription rollup before `set_progress` returns; it does not establish that import began. The remaining region also includes cancellation reads, path canonicalization, metadata/thumbnail/cache work, identity resolution and database publication. The watchdog subsequently failed this job after 7,209 seconds without a canonical library item. |

The helper's localhost `/ping` reports uptime/version; it does not itself contact YouTube or the NAS. A failed local readiness check therefore cannot be labeled a YouTube outage or NAS outage.

</topic>

<topic id="nas-cpu-and-localization" status="recorded">

## NAS, CPU and the localization studio

**NAS:** the configured media root is on `Z:`, mapped to `\\MIR\home`; SQLite is local. Existing path probes include successful multi-second responses. That establishes variable path latency, not a NAS outage during the two helper failures. No disconnect was induced. SMB connection-detail access was denied, so current route/session and DSM health were not established. Historical Synology context was read and validated; no historical remedy was applied.

**CPU / yt-dlp:** the inspected process snapshot contained no yt-dlp/Python downloader child. The desktop had over 1TB cumulative **logical** reads, which must not be reported as physical disk traffic. A later host counter sample showed the local C: device with queue length 33 and 0% idle, alongside other workloads. That snapshot does not identify the owner of earlier stalls. Formatted process counters had inconsistent aggregates; they are not a sound basis for assigning CPU blame.

**Idle localization — VV-FREEZE-008:** the canonical localization lane had zero queued and running jobs. The retained command-start window contained no localization/voice/ASR/TTS calls. Inspected readiness, preset and recent-item effects use visibility guards. No current evidence identifies idle dubbing inference as the cause. This does not prove zero startup cost or zero shared scheduler overhead.

These findings do not establish that the whole core needs replacement. They identify specific expensive paths and shared dependencies that must be distinguished from lower-layer Windows delays.

</topic>

<topic id="unresolved-causes-and-proof" status="unresolved">

## Causes still requiring direct attribution

1. **Why the exact helper children failed readiness.** Current diagnostics collapse HTTP timeout, response, parsing and version failures into the same result. Lock wait, verification, spawn and initialization phases lack a correlated failure receipt. Existing append-only helper logs lack sufficient timestamp/PID provenance; raw logs contain token material and were excluded from durable evidence.
2. **Why local native reads/flushes take seconds.** Their wall time includes scheduling, filesystem/filter and device waits. Current evidence cannot choose between device latency, competing I/O, filesystem/security filters or scheduling. Database size amplifies scanning but does not by itself explain a tiny flush taking seconds. The [SQLite WAL documentation](https://www.sqlite.org/wal.html) explains synchronization/checkpoint mechanics, not this machine's culprit.
3. **Exact original-job binding and lower-layer cleanup wait.** Native stacks now locate four old workers in thumbnail-cache size eviction before database publication (VV-FREEZE-012). The exposed diagnostics still do not canonically bind those TIDs to original job `6eafc025`, or identify the Windows device/filter responsible for slow deletion.

The current checkout has extensive preexisting edits. The initial shell-visible 0.1.205/native 0.1.206 discrepancy was resolved for the relevant core sources in the continuation below. It was a real filesystem-view discrepancy, not evidence that the running app was version 0.1.205. Frontend and other unchecked files remain outside that eight-file reconciliation.

Observed JS freeze/recovery pairs were approximately **321–608ms**. Multi-second command waits are a separate measured problem; neither proves an equally long JS main-thread freeze. The initial saved freeze report belonged to an older process and was not used as current-process proof.

</topic>

<topic id="continued-native-investigation" status="partly-unresolved" version="2">

## Continued investigation: native identity, host pressure and blocked workers

**Executable/source lineage resolved.** A hidden unpackaged read-only diagnostic queried the actual running process image path and opened it in the native filesystem view. Its stable SHA256 is `0c8edddb8cfa95a3109a02e02153033d5b8656711f20a631d6e28f802c19b46e`. It matches the recorded 0.1.206 installation. Hashes of the update receipt, build receipt and source manifest reconcile; the raw candidate matches after the exact documented Tauri `UNK` → `NSS` installer marker replacement. Eight relevant core files match the build manifest. This is not a full checkout audit or loaded-memory hash. Evidence: [native identity and provenance](2026-10-20_download_freeze_native_identity.json).

**The database admission cascade is now observed, not merely predicted — VV-FREEZE-011.** The native trace in the original 16:00–16:15 window contains nine `writer_admission_timeout` events. For example, preflight operation `3539429` failed admission while metadata writer `3539426` was active. That writer ultimately took **14.637 seconds**, predominantly in native reads, with zero quantized measured CPU. There is also an actual `maintenance_unavailable` terminal-write wait for job `058e6ee7`, followed by recovery/requeue. This proves shared-resource failure propagation; it does not identify the device/filter responsible for the native wait. Evidence: [original native trace window](2026-10-20_download_freeze_native_trace.json), [admission events](2026-10-20_download_freeze_native_admission.json).

**Physical storage latency is independently present later.** Valid direct PDH samples at **19:42:11–12 Brussels** show C: reads **75–85ms**, writes **62–116ms**, and queue **47–57**; D: reads **246–328ms**, queue **18–55**. Later valid desktop samples show fluctuating CPU and logical reads. Available RAM was approximately **86GB**. An unrelated comparison process was busy in earlier samples and exited naturally before follow-up; these samples cannot name it as the cause. Windows also recorded UDP ephemeral-port exhaustion at **14:26:15** and TCP local-endpoint exhaustion at **18:48:54**. Neither event proves why the helper failed at 16:05. Evidence and counter validity/error limits: [host I/O observations](2026-10-20_download_freeze_host_io.json).

**Exact WAL synchronization correlated — VV-FREEZE-013.** Operation `4520540` took2,898ms, including2,897.885ms across two native sync calls. Retained same-thread file flush pairs took2,496.72ms and401.03ms; their retained FileKey maps at later rundown to local `app.sqlite-wal`. A physical flush initiated by that same thread completed on **Disk1 in384.95ms**. The earlier interval remains unattributed. Subsequent independent partition queries map Disk1 to C:; a complete FileIO-to-device IRP parent chain remains unavailable. The available database stack records are compressed keys without a usable resolved flush stack, so the thumbnail-deletion filter evidence must not be transferred to this database operation. Evidence: [exact database flush](download_freeze_trace_20261020/VVFreeze20261020_44217741e665/decoded_scoped_03/exact_db_flush_positive.json).

**The healthy replacement is identified; failed startup flights are not.** Helper PID `460324` started at **16:12:35.660**, approximately **5.73 seconds after** the second single-job failure. It belongs to the active managed generation. A preexisting watcher began only at **16:12:34.721**, after both failures, so it cannot supply the missing failed-child PIDs or ports. Native helper stderr is empty; stdout has a startup marker for port 49680 but lacks adequate launch timestamps/PIDs. No raw tokens were copied. Evidence: [helper flight reconstruction](2026-10-20_download_freeze_helper_flights.json).

**Blocked workers remain after watchdog failure.** At the non-disruptive thread observation, six old `vv-job-worker` threads were still waiting. Wait Chain Traversal returned only each thread itself, with no owner or detected cycle. That API does not supply the raw filesystem or Rust-lock stack required to identify the exact call. Thread creation time near a job start is not a canonical job-to-thread binding. The existing exact worker registry is exposed during shutdown diagnostics, which was not triggered. Evidence: [worker/wait-chain observations](2026-10-20_download_freeze_wait_chain.json).

**There is a pre-admission diagnostic blind spot — VV-FREEZE-010.** `db::write_context` calls `ensure_dirs`, performing fourteen directory creation checks, before database admission. Runtime lookup also performs filesystem existence/canonicalization before operation registration. A worker blocked there is absent from active database-operation receipts. No self-deadlock was demonstrated in subscription rollup: contexts are explicitly released before reacquisition, and its transaction contains SQL only. This blind spot remains relevant; the captured thumbnail-eviction calls are separately established below.

**Elevated acquisition completed after operator authorization.** The owned WPR session saved a 6,964,641,792-byte trace and confirmed VoxVulgi PID431688 remained running. Its 30-second passive observation loop returned16 successful bridge health checks; a database write still reached2,898ms. Windows reports **175,584,701 dropped events**. Offline analysis must use positive surviving evidence only and separate recorder I/O on D:. The total start/rundown/merge interval was longer than the observation loop. No historical helper startup was recreated. Evidence: [capture receipt](download_freeze_trace_20261020/VVFreeze20261020_44217741e665/capture_receipt.json), [capture scope and limits](download_freeze_trace_20261020/VVFreeze20261020_44217741e665/acquisition_progress.json).

Investigation records, read-only diagnostic wrappers and owned recording/decoding processes were used. No fixes, builds, retries, media changes, queue mutations or existing app-process stops occurred. The accidental GP-164 and its confirmation entry were removed at the operator’s instruction; other existing steps and task contracts/status were untouched. Gameplans were subsequently retired by the operator.

</topic>

<topic id="native-finalization-call" status="confirmed-four-workers">

## Finalization located in thumbnail-cache eviction — VV-FREEZE-012

The saved native trace contains195 application stacks from four old download-worker threads (`450016`, `439404`, `508804`, `445160`) in media import → media preparation → filesystem removal. The matching PDB and actual call instructions identify the **512MiB thumbnail-cache size-eviction branch**, corresponding to `library.rs:4943`, called synchronously at `library.rs:4706`. Binary path strings `cache`/`thumbs`, the45-day constant and512MiB threshold corroborate the unnamed function; a misleading nearest-symbol label was rejected. Matching file events identify local APPDATA thumbnail JPGs.

This puts observed workers in local cache housekeeping before library database publication. It is a confirmed critical-path coupling, independent of whether the downloaded MKV is on the NAS. The routine scans cache metadata, sorts entries and removes files before returning; it has no internal cancellation/batch bound.

This does **not** canonically bind these TIDs to original job `6eafc025`, prove one delete remained blocked continuously, or identify the Windows device/filter causing the delay. Five old threads remained alive at20:32; one had exited, and some CPU totals increased. Evidence: [native finalization analysis](2026-10-20_download_freeze_finalization.json).

</topic>

<topic id="operator-requirements-preserved" status="recorded">

## Requirements preserved for the later decision

- Consistent single/batch-single and subscription lanes for YouTube, Instagram and TikTok, with singles usable while subscriptions continue.
- YouTube channel/playlist subscriptions; Instagram channel subscriptions with per-channel optional reels and stories; TikTok single/channel workflows.
- Multiple libraries, including NAS destinations.
- Preserve the configured destination and queued work through outages; resume when it returns. Do not silently substitute a host folder.
- A host download folder for unconfigured new users remains a tentative suggestion.
- Treat database readiness and media-destination readiness as separate dependencies. The operator's wording about waiting for the DB is preserved in the machine-readable record.

No fix, timeout increase, weaker durability, data deletion, core rewrite, or recovery action was selected or authorized by this diagnostic record.

</topic>

<topic id="helper-version-and-storage-continuation" status="partly-unresolved" updated_at="2026-10-21">

## Fresh production helper failure and storage attribution

**VV-FREEZE-014:** canonical job `41e154e9-2a13-4e41-9ffb-0bde8f54595e` failed after32,064ms with `npm_version=false`; every payload-byte integrity predicate passed. The version probe runs `npm.cmd --version` with a15-second command budget, but execution, cancellation, timeout and output-collection errors are collapsed into `None`. Empty/nonzero output also loses its reason. Rejecting this measurement marks the installed payload unavailable and clears the managed helper slot; source proves child teardown if that slot is populated, but this job receipt does not prove a healthy child was killed.

An owned wrapper probe returned the expected `11.17.0` in11.010seconds including cleanup, within its deadline. A separate owned helper run did not become ready during approximately57.5seconds after spawn; a later instrumented exact-entrypoint run became ready in2.410seconds. These prove intermittent startup behavior, not the exact historical timeout cause. The probes used contained scratch state and verified owned-process cleanup. [Helper continuation](2026-10-20_download_freeze_helper_continuation.json) preserves deviations, timings, source anchors and remaining unknowns.

**Storage attribution advanced:** independent partition queries map Disk1 to C:. Retained request ancestry binds that disk to Port1/Bus4/Target0/LUN0; the same endpoint has synchronize-cache requests lasting up to1,759.362ms during the DB window. Unrelated processes also experienced slow I/O on Disk1. Exact DB-flush-to-controller request ancestry remains missing, and these observations do not identify a defective disk, filter driver or competing process. A proposed compressed-stack dictionary reconstruction was rejected because keys were reused and applicable generations were lost. No database GUI/filter stack attribution from that reconstruction is accepted. [StorPort evidence](2026-10-20_download_freeze_storport_continuation.json), [rejected reconstruction](2026-10-20_download_freeze_stack_dictionary_assessment.json).

A narrower fresh trace finalized successfully and supplied usable full stacks and request ancestry for the exact checkpoint windows, despite continued event loss. Its configured scope is recorded in the [targeted recording plan](2026-10-20_download_freeze_targeted_record_plan.json); configuration alone proves neither successful capture nor zero event loss. No fixes or production retries were performed.

</topic>

<topic id="local-writeback-cause" status="confirmed-mechanism-owner-unresolved" updated_at="2026-10-21">

## Local database writeback wait located — VV-FREEZE-015

The fresh trace directly links checkpoint `5445670` to a3.142-second second file flush on thread454752. Inside it,35 sequential Disk1 writes total155,648bytes (152KiB) and accumulate2,715.1433ms response time; the final physical flush takes205.987ms. All35 write starts have exact-QPC full stacks and within-lifetime controller-request ancestry to Port1/Bus4/Target0/LUN0. Another checkpoint independently shows the same mechanism with23 writes.

Resolved stacks place the caller in NTFS cache flushing, synchronous noncached writes and `NtfsWaitOnIo` → `KeWaitForSingleObject`. The critical symbols were verified against captured module identities, PE function extents and the actual imported wait call; preceding-symbol shorthand was not accepted as the sole proof. Time before the final physical flush includes dirty-page/writeback I/O, rather than being entirely a device-free delay. Some file keys differ; not every written byte is proven to be SQLite page data.

This proves how the local checkpoint stalls: a series of small synchronous storage writes accumulates seconds. It does not yet explain why each request is slow or distinguish the device, miniport/controller path or competing storage work. The stack does not establish a NAS or specific filter-driver cause. The5.65GB trace has10,877,167 decoded lost events (WPR summary10,877,166); stack/image output caps also apply, although the exact checkpoint windows and35 write-start stacks survived. Recording itself adds I/O.

[Writeback request evidence](download_freeze_targeted_trace_20261020/VVDownloadTargeted_7a4fde2536bc/decoded_targeted_01/checkpoint_writeback_correlations.json), [verified wait-stack examples](download_freeze_targeted_trace_20261020/VVDownloadTargeted_7a4fde2536bc/decoded_targeted_01/checkpoint_5445670_wait_stack_examples.json), [fresh canonical observations](2026-10-21_download_freeze_targeted_observation.json).

The passive trace also records66 managed Node and52 command-shell starts, with NPM prefix/CLI reads. It does not preserve an exact failed npm terminal outcome. [Production helper activity](2026-10-21_download_freeze_helper_targeted_processes.json) records lifetime-safe matches and limits. No fixes, download retries or production controls were applied.

</topic>

<topic id="application-repairs-20261021" status="implemented">

## Authorized application repairs

Six scoped repairs were implemented with subagents: authenticated helper-version reuse and bounded lifecycle waits; warm database-path reuse without directory bootstrap; independent lane dispatch with shared fair pacing; bounded generation-aware identity lookup; asynchronous coalesced thumbnail cleanup; and durable waiting at the configured destination without silent local fallback or a finite retry limit. Existing database durability, checkpoint policy and admission limits were preserved. yt-dlp was excluded.

All **23 focused tests passed** in one bundled test-binary invocation. One canonical cached CoreOnly desktop build passed at **0.1.206**, without a version/changelog change or payload refresh. The published executable SHA-256 is `f2da1a26da3f78c068996c1714414e68e37b1fcff44a977c9d9fe536306d2d6f`.

The isolated packaged executable passed startup/backend reads with zero canonical jobs and no maintenance backpressure. The [loaded Jobs screenshot](../snapshots/download_freeze_fixes_20261021/jobs_loaded_1792544611399.png) was directly inspected: readable controls, empty queue, no overlap. Smoke-controller timing/schema failures are preserved in the [result](../../.local/download_freeze_fixes_headless_20261021_04/result.json), alongside independent visual/backend review; no further build or product change followed them.

The [machine-readable repair record](2026-10-20_download_freeze_causes.json) links the six changes, focused test/build logs and limits. **No real provider download or NAS outage was exercised.** Lower-layer Windows storage latency and the exact historical discarded helper-probe outcome remain unresolved. The rebuilt executable/installer are published under `product/desktop/build_target/Current/release`; they were not installed, and no existing app/helper was stopped or restarted.

</topic>
