---
file_id: wp-0392-sourcebook-facial-nas-video-v1-refinement
file_kind: refinement
updated_at: "2026-12-28"
---

<topic id="nas-video" wp="WP-0392">

# NAS-first Sourcebook video analysis

After WP-0391, implement VV-SB-POLICY-041–042 and VV-SB-TD-031–032. Analyze and track read-only originals through the configured NAS first. Where a commission requests derivatives, produce selected 4 fps frames with actual stream PTS, timebase and lineage. Keep derived counts separate from original credit. Validate the existing short-window command and new bounded coverage independently before the 2,000,000-frame resource workload. Preserve prior host observations, paths and source bytes.

## Research basis

WP-0375 and WP-0388 already supply local library ID resolution, short-offset sampling, typed refusal and attributable video evidence. Current `sourcebook_still` returns PNG bytes after a requested seek. The bulk contract needs actual decoded PTS and timebase. Reuse the host's read-only, file-only, admission and registration boundary and the Facial kit's tracking decisions. Follow the design's rational 250 ms slots, verified preroll and drain, scene-bound tracks and representative observations. A timestamp-rewritten FFmpeg `fps` output or independently seeking each grid point does not establish exact source lineage and coverage. [Reviewed Facial video design](../../../../facial/governance/research-facial-kit.md#video-sampling-and-coverage) · [VoxVulgi research](../../research/sourcing_manager_planning_20261203/FACIAL_RESEARCH_20261228.md) · [Existing short-window packet](WP-0375_SOURCEBOOK_VIDEO_STILLS_v1.json) · [FFmpeg fps filter source](https://github.com/FFmpeg/FFmpeg/blob/master/libavfilter/vf_fps.c)

## Red team

- A requested slot can have no unique source frame. Verify actual PTS, stream and timebase with independently reviewed golden schedules for offset streams, VFR, B-frames, equal or missing PTS, ties, repeated frames and chunk seams. Preserve slot gaps and exact duplicate lineage.
- A cut, crossing, reflection or short cameo can break continuity or escape 4 fps. Record coverage gaps and per-duration recall. Exercise scene separation, targeted resampling, partial track assignment, split and selective undo with restart.
- A missing mount, changed source, or interrupted decoder can orphan a result. Report unavailable roots, fence changed bytes, restore the committed cursor and verify overlap against uninterrupted output. Recheck hashes and paths before and after bounded runs.
- Scale can conceal decode overrun or derivative storage growth. Freeze bandwidth, scratch, memory and interaction budgets before the 2,000,000-frame resource run. Report offered, requested, decoded, uniquely selected and separately reviewed counts with no inference about library credit.

## Execution

Prove NAS path resolution, timestamp and replay on bounded approved clips. Assess track quality with a held-out labeled set against an exact-seek baseline and compare 2, 4 and 8 fps and targeted resampling. Run the stated resource case with bounded local scratch and independent counters. Inspect hidden packaged UI, receipts and separate canonical lineage, original and derivative facts. Record the supported envelope and any measurements that remain unavailable.

</topic>
