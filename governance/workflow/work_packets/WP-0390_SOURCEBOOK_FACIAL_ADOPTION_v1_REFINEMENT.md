---
file_id: wp-0390-sourcebook-facial-adoption-v1-refinement
file_kind: refinement
updated_at: "2026-12-28"
---

<topic id="sourcebook-adoption" wp="WP-0390">

# Sourcebook Facial adoption

VoxVulgi is the first consumer of the published Facial kit under the separate implementation mandate. Add per-face People and Looks, unnamed grouping, manual faces, tags, trusted exemplar review and conflict-aware corrections to the existing Gallery flow. Show suspected wrong-person cases in the individual job context. Keep the existing Facial folder and direct original-review flow available. Implement VV-SB-POLICY-035–039 and VV-SB-TD-023–027 with the current filing, link and credit rules in VV-SB-POLICY-003–007 and VV-SB-TD-002–005. WP-0389 remains the completed trial and research record. WP-0391 and WP-0392 carry scale and video proof.

## Research basis

The reviewed design compares conservative grouping and independent assignment with Apple Photos, Google Photos, Immich and PhotoPrism, and documents the differences between face-measure and Facial's current alignment, preprocessing and tract versions. Use the existing Match decision kernels via the released kit with explicit profile parity. Keep the pinned Sorter Core decision-only path and reuse VoxVulgi's SurrealDB, host locator and filing, Sourcebook item relations, tags and evidence. The working tree pins `cui-sort-core` 0.2.0 at `e7e5837e632f17f7b6d4e1765bd940a423cd2e39`. Establish live owner, exact release, model and dependency compatibility through create-assets before installing the consumer pin. Candidate consumer verification and published adoption are both required. [Reviewed Facial design](../../../../facial/governance/research-facial-kit.md#component-and-data-contracts) · [VoxVulgi research](../../research/sourcing_manager_planning_20261203/FACIAL_RESEARCH_20261228.md) · [Sourcebook plan](../../research/sourcing_manager_planning_20261203/SOURCEBOOK_PLAN.md#facial-consumer) · [Current desktop dependencies](../../../product/desktop/src-tauri/Cargo.toml)

Existing paths: `sourcebook_buckets.rs` and `voxvulgi_adopt::filing` own current bucket and move integration. Gallery and BucketBar present selection and known assignments. The existing original review has its own subject/job and hash evidence. Add a host-owned face relation with explicit Person-to-subject mapping. Keep recognition results, confirmed relations, tags, physical operations and credit effects individually inspectable.

## Red team

- A group photo can have competing matches, a missed face or a revived stale proposal after an exemplar change. Freeze review inputs, expose ambiguity, recheck revisions, allow manual correction and preserve the original review through reanalysis.
- A batch can apply to the visible slice, change a group link or create misleading credit. Verify frozen canonical membership across pages. Preview all link and home effects. Independently reconcile byte hash, one physical home and unrelated links. Keep existing original-review credit separate.
- A crash after some actual moves can leave completion uncertain. Exercise K of N, before and after rename and commit, both-location conflict and replay. Require exact per-item receipts, independent readback and compensating undo or an explicit conflict. Preserve successful independent face decisions.
- An app can appear to work while consuming a provisional or different package. Correlate candidate evidence, Portal release/source readback, the locked host dependency and packaged runtime. Verify rollback and appeal to the existing manual flow with confirmed data intact.

## Execution

First prove the exact candidate and host adapter. Then exercise the group-photo and wrong-person walkthrough and freeze a bounded local pilot before promoting suggestions. Add batch preview, apply, retry and undo through existing paths. Close with independent adoption and rollback plus a new-context run from the built-in manual, hidden UI snapshots, semantic audits and canonical readback.

</topic>
