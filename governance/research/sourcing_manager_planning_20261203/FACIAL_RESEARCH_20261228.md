---
file_id: VV-FACIAL-RESEARCH-20261228
file_kind: research
updated_at: "2026-12-28"
---

<topic id="scope">

# Facial research

Research only. The proposed reusable local image sorter should offer face-group suggestions and explicit operator tagging for large Windows libraries. No implementation, release, or benchmark was performed.

</topic>

<topic id="local-boundaries">

# Existing ownership

The inspected [Facial identity.rs](../../../../facial/product/src/identity.rs) uses tract CPU ONNX, YuNet detection, five-point ArcFace alignment and 512-dimensional embeddings. Its unavailable state fails closed. The Work Portal lists face-measure revision 2, ID 23156964-e01a-533e-a4a9-7a759fc6f89c, covering alignment, embeddings, quality, landmarks, pose and likeness. Verify the exact package interfaces and revision before adoption.

[Facial grouping](../../../../facial/product/src/match_store/grouping.rs) explicitly separates regenerable machine clusters from operator assignments, constraints, Looks and People. Its [WP-089](../../../../facial/governance/workpackets/wp-089-match-unnamed-face-groups-v1.yaml) describes strict defaults, calibration and operator naming. The packet is marked in progress. [Review](../../../../facial/product/src/review.rs) uses content hashes and a replayable decision ledger. [Group UI](../../../../facial/product/src/ui_match_groups.rs) uses cached projections and deferred background work.

VoxVulgi [BucketBar](../../../product/desktop/src/features/sourcebook/BucketBar.tsx) manages research buckets. [sourcebook_buckets.rs](../../../product/desktop/src-tauri/src/sourcebook_buckets.rs) states Sorter Core owns definitions and decisions while SurrealDB owns physical homes. [sourcebook_handoff.rs](../../../product/desktop/src-tauri/src/sourcebook_handoff.rs) returns linked groups and paged research context on task resume. Existing folder handoff should remain host-owned. Sourcebook Kit revision 5 owns research workflow. CUI Studio Sorter Core revision 4 (00d4ab5c-6513-49aa-86af-b5cb813b8013) already supports bucket assignments, persistent decisions and recoverable copies. Reuse those decisions and let the host enforce its own move or copy policy.

Use Facial as a kit composed of the existing measurement and sorting capabilities, a small grouping layer and a separate review interface. Test the grouping and correction logic with both the standalone app and VoxVulgi before fixing the interface. Keep library identity, filesystem destinations, subject tags, persistence and operator authorization in each host. Catalog ownership and exact callable compatibility require verification before changes.

</topic>

<topic id="field-patterns">

# Field patterns

[Immich](https://github.com/immich-app/immich/blob/main/docs/docs/features/facial-recognition.md) separates detection and embedding from incremental density-based grouping. [PhotoPrism](https://github.com/photoprism/photoprism/blob/develop/internal/ai/face/README.md) documents core-only clustering, ambiguous borders left unassigned, model-specific quality gates and provenance. [PhotoPrism's user guide](https://github.com/photoprism/photoprism-docs/blob/develop/docs/user-guide/ai/face-recognition.md) distinguishes manual assignments and model migrations. [Google Photos](https://support.google.com/photos/answer/6128838?hl=en) offers Same, Different and Not sure group suggestions; [Apple Photos](https://support.apple.com/en-nz/108795) supports naming, search and merges. [Samsung Gallery staff](https://r1.community.samsung.com/t5/%EC%84%9C%EB%B9%84%EC%8A%A4-%EA%B8%B0%ED%83%80/%EC%96%BC%EA%B5%B4%EB%B3%84-%EA%B7%B8%EB%A3%B9%ED%95%91-%EC%9E%91%EB%8F%99%EB%B0%A9%EC%8B%9D/td-p/34644984) describes local-only clustering.

[NIST identification evaluation](https://nvlpubs.nist.gov/nistpubs/ir/2019/NIST.IR.8271.pdf) documents high similarity for twins and lookalikes. A score is not a probability of identity. Prefer conservative proposals, separation of manual truth from machine output, explicit rejection and undo, and abstention when competing groups are close. Use multiple representative exemplars and check group consistency before merges. Calibrate on held-out local identities including lookalikes, pose, illumination and age variation. [MagFace](https://arxiv.org/abs/2103.06627) and [SER-FIQ](https://arxiv.org/abs/2003.09373) show model-dependent quality approaches. Detector confidence alone cannot establish identity quality.

[ImageDedup](https://github.com/idealo/imagededup/blob/master/README.md) separates perceptual hashes from CNN similarity. [Immich search](https://github.com/immich-app/immich/blob/main/docs/docs/features/searching.md) uses CLIP for contextual search. Exact file equality, visual duplicates, semantic tags and face identity are different relations. Offer review before filing or moving originals. Preserve metadata and sidecars, and use reversible host operations. [PhotoPrism metadata](https://github.com/photoprism/photoprism-docs/blob/develop/docs/user-guide/library/metadata.md) illustrates sidecar precedence.

</topic>

<topic id="runtime-and-scale">

# Runtime and scale

[ort](https://github.com/pykeio/ort) exposes ONNX Runtime to Rust. Compare it to existing tract before adding native libraries. [ORT threading](https://onnxruntime.ai/docs/performance/tune-performance/threading.html) documents per-session thread pools. Bound decode and inference concurrency to avoid oversubscription. [DirectML](https://onnxruntime.ai/docs/execution-providers/DirectML-ExecutionProvider.html) requires sequential execution, disabled memory patterns and no concurrent Run calls on one session. Benchmark CPU first and GPU only with a measured benefit and fallback.

[InsightFace](https://github.com/deepinsight/insightface) distinguishes MIT source from noncommercial research pretrained models. [OpenCV Zoo](https://github.com/opencv/opencv_zoo/blob/main/README.md) directs readers to individual model licenses. Pin exact model hashes, provenance, preprocessing and license. Verify redistribution rights for each artifact before packaging. YuNet and SFace are candidates, with different embedding contracts from the existing 512-dimensional Facial model.

At 500,000 and 2,000,000 faces, 512 float32 values alone occupy about 0.95 and 3.81 GiB respectively, excluding metadata and index overhead. These are arithmetic estimates for vector storage alone. [scikit-learn DBSCAN](https://github.com/scikit-learn/scikit-learn/blob/main/sklearn/cluster/_dbscan.py) warns that neighborhood storage may grow quadratically. [FAISS index guidance](https://github.com/facebookresearch/faiss/wiki/Guidelines-to-choose-an-index) describes HNSW memory and speed tradeoffs. Avoid materializing all pairs. Test bounded exact scans and indexed candidates with exact reranking, measuring candidate recall and group contamination. Store versioned embeddings and checkpoint work so grouping can rerun without decoding every original.

</topic>

<topic id="video">

# Video sampling

[Immich FAQ](https://github.com/immich-app/immich/blob/main/docs/docs/FAQ.mdx) describes thumbnail-only video recognition. [FFmpeg thumbnail](https://ffmpeg.org/ffmpeg-filters.html#thumbnail) selects representative frames in buffered batches and does not guarantee face coverage. [Video face clustering research](https://openaccess.thecvf.com/content_ICCV_2019/papers/Tapaswi_Video_Face_Clustering_With_Unknown_Number_of_Clusters_ICCV_2019_paper.pdf) uses track continuity and simultaneous faces as constraints. [Temporal subsampling](https://www.idiap.ch/~odobez/publications/LeHeiliWuOdobez-ICPR2016.pdf) studies detection and tracking tradeoffs.

Test bounded temporal and shot samples with face-quality selection, multiple exemplars and timestamps. Track continuity can fail at cuts and occlusions. Mirrors, compositing and repeated appearances can violate simultaneous-face assumptions. Mark sampled coverage explicitly and allow targeted resampling. Preview whole-track effects before naming, and preserve track-level corrections.

</topic>

<topic id="experiments">

# Recommended sequence

For the first walkthrough, choose one group shot with two known members and an unknown face. Show each face as its own suggestion. Let the reviewer confirm one, correct the second, leave the third unnamed and undo the correction. Search should return the same single image for either confirmed member. Keep its one physical home and allow a deliberate bucket change through the existing sorter. A suggestion must never increment the count of visually verified originals.

1. Verify the pinned face-measure contract and current host integration points. Benchmark existing tract inference against ORT only if throughput or packaging warrants it. Record hardware, model hashes, decode time, inference time, peak RAM, disk usage and cancellation latency.
2. Run a local labeled evaluation with distinct identities split between calibration and evaluation. Include lookalikes, duplicate photos, tiny faces, profiles and low light. Measure false merges, false splits, unassigned rate, review actions and pairwise precision/recall. Select thresholds from observed tradeoffs.
3. Exercise 500k and 2M face index workloads with representative distributions. Synthetic vectors may measure resource scaling only. Compare exact and approximate neighbor recall, build/update time, memory, restart and deletion behavior. Validate actual grouping on labeled faces.
4. Prototype read-only suggestions with manual name, split, merge, reject and undo. Preserve decisions across regrouping and model migration. Preview folder and tag changes before committing through host operations.
5. Evaluate video sampling against manually reviewed clips, including short appearances and cuts. Report missed tracks and processing cost before expanding coverage.

No experiment results are available here. Existing source and published examples establish design precedents. Throughput, accuracy, packaging suitability and cross-project compatibility remain unproven.

</topic>
