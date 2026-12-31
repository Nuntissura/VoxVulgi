---
file_id: WP-0393-R01
file_kind: refinement
updated_at: 2026-12-28
---
<topic id="scope" wp="WP-0393" version="1">

YouTube queue and subscription states

The operator approved the archive review and requested implementation. Separate queued and running refresh attempts from waiting and transferring videos, count all matching jobs, and give each saved source a truthful current state.
Product spec §8.1 and technical design library projections, VV-0393-POLICY-001 and VV-0393-TD-001. This revision supersedes list-first defaults for subscription browsing only. Keep other media modules and the existing NAS layout intact.

Use grouped canonical jobs and memberships, distinct from download history. Show total vs eligible, last check, cooldown once, retry and attention. Never treat missing data as zero or idle as current.

Research and reuse

The installed profile review in WP-0342/archive_review_20261228 compared 255 old entries, 413 saved sources, 20,982 loose files and 23,402 shared paths. An archive of 107 entries produced 106 linked videos. Active-only checks showed zero while 490 checks waited. See the before screenshots and design.html. Tube Archivist https://docs.tubearchivist.com/downloads/ separates ignored downloads and manual requeue. Its https://docs.tubearchivist.com/channels/ uses source navigation. Immich https://docs.immich.app/features/libraries/ demonstrates why a missing external file needs separate treatment. Microsoft https://learn.microsoft.com/en-us/windows/apps/design/controls/collection-commanding recommends contextual actions with a visible route. Portal discovery on Work Software Assets found rss 2, hsscrap 2 and Facial 3 for acquisition, provenance and recognition. This work belongs to existing VoxVulgi media, job and storage owners. Avoid a new shared service, second gallery engine or fork.

Red team

Partial reads can misrepresent totals. Duplicate paths can affect several sources. A disconnected NAS can look empty. Use grouped canonical jobs and memberships, distinct from download history. Show total vs eligible, last check, cooldown once, retry and attention. Never treat missing data as zero or idle as current. Reuse scope keys for stale-result rejection and existing receipts for recovery. No production cleanup or subscription mutation in development.

MT-01 implements the scoped change and focused tests. MT-02 checks the integrated flow on a hidden isolated build. Queued checks and videos have separate counts even across batches. Stopped, checking, waiting, downloading, failed, retrying and up to date reflect the underlying signals. Include stale and failed reads. Update contract and board together.

</topic>
