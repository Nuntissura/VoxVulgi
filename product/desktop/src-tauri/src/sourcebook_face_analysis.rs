//! One bounded, explicit Sourcebook analysis operation.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, MutexGuard},
};

use facial_kit::review::{
    rebind_reviewed, AnalysisRegion, FaceLineage, FaceStamp, RebindCoverage, RebindHold,
    RebindOutcome, Region, SourceStamp,
};
use facial_kit::{
    embedding::{cosine_checked, Embedding, DIMENSION},
    recognition::{
        rank_trusted, suggest, Competition, RankedMatch, ScoredExemplar, Suggestion,
        SuggestionPolicy,
    },
};
use facial_kit_inference::{FaceObservation, FaceOutcome, FaceRejection};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_sourcebook_host::{read_store_rows, ErrorCode, Host, SbError};

use super::{super::sourcebook_facial_inference as inference, store};

static ANALYSIS: Mutex<()> = Mutex::new(());
const LINEAGE_MIN_IOU: f32 = 0.5;
const MAX_EXACT_REFERENCES: u32 = 16;

pub(in super::super) fn acquire() -> Result<MutexGuard<'static, ()>, SbError> {
    ANALYSIS.try_lock().map_err(|_| {
        SbError::new(
            ErrorCode::Busy,
            "A Sourcebook image analysis is already running.",
        )
        .with_retry_after(500)
    })
}

struct Reference {
    face_id: String,
    person_id: String,
    look_id: String,
    families: Vec<String>,
    embedding: Vec<f32>,
}

#[derive(Default)]
pub(in super::super) struct GalleryCache {
    revision: Option<u64>,
    images: BTreeMap<store::Source, (u64, BTreeMap<String, Vec<f32>>)>,
}

impl GalleryCache {
    fn for_revision(&mut self, revision: u64) {
        if self.revision != Some(revision) {
            self.images.clear();
            self.revision = Some(revision);
        }
    }
}

fn exact_gallery(
    host: &Host,
    trial: &SurrealTrial,
    current: &store::Source,
    models: &inference::ReviewModels,
    current_families: &[String],
    cache: &mut GalleryCache,
) -> Result<Option<Vec<Reference>>, SbError> {
    let port = host.port();
    let (trusted, next) = store::list(
        port,
        &current.workspace,
        store::ListScope::Trusted,
        "",
        MAX_EXACT_REFERENCES,
    )?;
    if next.is_some() {
        return Ok(None);
    }
    let keys = trusted
        .iter()
        .filter_map(|row| match &row.fact {
            store::Fact::Trusted { face_id, .. } => {
                Some([format!("face.{face_id}"), format!("placement.{face_id}")])
            }
            _ => None,
        })
        .flatten()
        .collect();
    let facts = store::read_records(port, &current.workspace, &keys)?;
    let mut eligible = BTreeMap::<_, Vec<_>>::new();
    for row in trusted {
        let store::Fact::Trusted {
            face_id,
            look_id,
            generation,
            authorization: Some(auth),
        } = row.fact
        else {
            continue;
        };
        if generation != models.generation
            || auth
                .capture_families
                .iter()
                .any(|id| current_families.contains(id))
        {
            continue;
        }
        let Some(anchor) = facts
            .get(&format!("face.{face_id}"))
            .filter(|row| row.active)
        else {
            continue;
        };
        let store::Fact::Face { face } = &anchor.fact else {
            continue;
        };
        if face.source.asset == current.asset {
            continue;
        }
        let Some(assignment) = facts
            .get(&format!("placement.{face_id}"))
            .filter(|row| row.active && row.rev == auth.assignment_revision)
        else {
            continue;
        };
        let store::Fact::Placement {
            person_id,
            look_id: Some(current_look),
            origin: store::AssignmentOrigin::Individual,
            ..
        } = &assignment.fact
        else {
            continue;
        };
        if *current_look != look_id {
            continue;
        }
        eligible.entry(&face.source).or_default().push((
            face_id, person_id.clone(), look_id, auth.capture_families
        ));
    }
    let mut references = Vec::new();
    for (source, entries) in eligible {
        let wanted = entries.iter().map(|entry| entry.0.as_str()).collect();
        let Some(mut vectors) = measure_reference_image(host, trial, source, models, cache, &wanted)? else {
            return Ok(None);
        };
        for (face_id, person_id, look_id, families) in entries {
            let Some(embedding) = vectors.remove(&face_id) else {
                return Ok(None);
            };
            references.push(Reference { face_id, person_id, look_id, families, embedding });
        }
    }
    Ok(Some(references))
}

fn measure_reference_image(
    host: &Host,
    trial: &SurrealTrial,
    source: &store::Source,
    models: &inference::ReviewModels,
    cache: &mut GalleryCache,
    wanted: &BTreeSet<&str>,
) -> Result<Option<BTreeMap<String, Vec<f32>>>, SbError> {
    let port = host.port();
    let Ok(current) = store::source_row(port, &source.asset) else {
        return Ok(None);
    };
    if current.source != *source {
        return Ok(None);
    }
    if let Some((revision, vectors)) = cache.images.get(source) {
        if *revision == current.item_revision && wanted.iter().all(|id| vectors.contains_key(*id)) {
            if inference::verify_review_original_in_store(host, trial, &source.asset, *revision).is_err() {
                return Ok(None);
            }
            return Ok(Some(vectors.clone()));
        }
    }
    let Ok(image) =
        inference::review_image_in_store(host, trial, &source.asset, current.item_revision)
    else {
        return Ok(None);
    };
    let Ok(detected) = models.engine.analyze(&image.raster) else {
        return Ok(None);
    };
    if detected.len() > store::MAX_ANALYSIS_FACES {
        return Ok(None);
    }
    let (faces, complete) = observations(detected, image.raster.dimensions());
    let (anchors, next) = store::list(
        port,
        &source.workspace,
        store::ListScope::Source(source),
        "",
        200,
    )?;
    if !complete || next.is_some() {
        return Ok(None);
    }
    let (faces, _) = associate(source, &anchors, faces, complete)?;
    let vectors: BTreeMap<_, _> = faces
        .into_iter()
        .filter_map(|row| row.observation.face_id.zip(row.embedding))
        .filter(|(id, _)| wanted.contains(id.as_str()))
        .collect();
    if cache.images.len() < MAX_EXACT_REFERENCES as usize {
        cache.images.insert(source.clone(), (current.item_revision, vectors.clone()));
    }
    Ok(Some(vectors))
}

fn score(
    generation: &str,
    values: &[f32],
    quality: Option<f32>,
    policy: inference::ReviewPolicy,
    references: &[Reference],
    negatives: &BTreeSet<&str>,
) -> store::Proposal {
    let query = Embedding {
        generation,
        dimension: DIMENSION,
        values,
    };
    let mut scores = Vec::new();
    for reference in references {
        let candidate = Embedding {
            generation,
            dimension: DIMENSION,
            values: &reference.embedding,
        };
        let Ok(similarity) = cosine_checked(query, candidate) else {
            return blocked("embedding_failed");
        };
        scores.push((
            reference,
            ScoredExemplar {
                person: &reference.person_id,
                look: &reference.look_id,
                face: &reference.face_id,
                similarity,
            },
        ));
    }
    let ranked = rank_trusted(scores.iter().map(|(_, score)| *score), negatives);
    let decision = suggest(
        ranked.as_ref(),
        quality,
        Competition::Complete,
        SuggestionPolicy {
            minimum_quality: policy.minimum_quality,
            minimum_similarity: policy.minimum_similarity,
            minimum_margin: policy.minimum_margin,
        },
    );
    match (decision, ranked) {
        (Suggestion::Suggested, Some(ranked)) => supported_proposal(ranked, scores, policy),
        (Suggestion::Ambiguous, _) => blocked("ambiguous"),
        (Suggestion::Unknown, _) => blocked("unknown"),
        (Suggestion::QualityBlocked, _) => blocked("quality_blocked"),
        (Suggestion::CompetitionInsufficient, _) => blocked("competition_insufficient"),
        _ => blocked("unavailable"),
    }
}

fn supported_proposal(
    ranked: RankedMatch<'_>,
    mut scores: Vec<(&Reference, ScoredExemplar<'_>)>,
    policy: inference::ReviewPolicy,
) -> store::Proposal {
    scores.retain(|(_, score)| {
        score.person == ranked.winner.person
            && score.look == ranked.winner.look
            && score.similarity >= policy.minimum_similarity
    });
    scores.sort_by(|(_, a), (_, b)| {
        b.similarity
            .total_cmp(&a.similarity)
            .then_with(|| a.face.cmp(b.face))
    });
    let mut used = BTreeSet::new();
    let mut ids = Vec::new();
    for (reference, _) in scores {
        if reference
            .families
            .iter()
            .all(|family| !used.contains(family))
        {
            used.extend(reference.families.iter().cloned());
            ids.push(reference.face_id.clone());
        }
    }
    if ids.len() < policy.minimum_independent_exemplars {
        return blocked("support_insufficient");
    }
    store::Proposal {
        person_id: Some(ranked.winner.person.to_owned()),
        look_id: Some(ranked.winner.look.to_owned()),
        exemplar_ids: ids,
        competitor_person_id: ranked
            .runner_up
            .map(|candidate| candidate.person.to_owned()),
        reason: "suggested".into(),
    }
}
fn identify(
    host: &Host,
    trial: &SurrealTrial,
    source: &store::Source,
    models: &inference::ReviewModels,
    facts: &[store::Record],
    families: Option<&[String]>,
    faces: &mut [ObservedFace],
    cache: &mut GalleryCache,
) -> Result<(), SbError> {
    let enabled = models.policy.zip(families);
    if let Some((policy, families)) = enabled {
        let references = exact_gallery(host, trial, source, models, families, cache)?;
        for face in faces {
            let Some(values) = face.embedding.as_ref() else {
                continue;
            };
            let Some(references) = references.as_ref() else {
                continue;
            };
            let face_id = face
                .observation
                .face_id
                .as_deref()
                .unwrap_or(&face.observation.observation_id);
            let negatives = facts
                .iter()
                .filter(|row| row.active)
                .filter_map(|row| match &row.fact {
                    store::Fact::Negative {
                        face_id: known,
                        person_id,
                    } if known == face_id => Some(person_id.as_str()),
                    _ => None,
                })
                .collect::<BTreeSet<_>>();
            face.observation.proposal = Some(score(
                &models.generation,
                values,
                face.observation.trust_evidence.as_ref().map(|evidence| evidence.quality),
                policy,
                references,
                &negatives,
            ));
        }
    } else {
        let reason = if models.policy.is_none() {
            "review_policy_unavailable"
        } else {
            "acquisition_unavailable"
        };
        for face in faces.iter_mut().filter(|face| face.embedding.is_some()) {
            face.observation.proposal = Some(blocked(reason));
        }
    }
    Ok(())
}

struct ObservedFace {
    observation: store::Observation,
    embedding: Option<Vec<f32>>,
    pose: Option<store::ExemplarPose>,
}

pub(super) struct UnnamedFace {
    pub item_id: String,
    pub content: String,
    pub face_id: String,
    pub region: [f32; 4],
    pub families: Vec<String>,
    pub quality: f32,
    pub embedding: Vec<f32>,
}

pub(super) fn unnamed_faces(
    host: &Host,
    row: &store::SourceRow,
    saved: &store::AnalysisRow,
    models: &inference::ReviewModels,
) -> Result<Vec<UnnamedFace>, SbError> {
    let mut anchors = Vec::new();
    let mut unnamed = BTreeMap::new();
    for face in &saved.analysis.faces {
        let face_id = face.face_id.as_ref().unwrap_or(&face.observation_id);
        let facts = store::face_facts(host.port(), &row.source, face_id)?;
        let reviewed = facts.iter().any(|entry| {
            entry.active
                && matches!(
                    entry.fact,
                    store::Fact::Placement { .. } | store::Fact::Disposition { .. }
                )
        });
        anchors.push(store::Record {
            workspace: row.source.workspace.clone(),
            rev: saved.rev,
            active: true,
            fact: store::Fact::Face {
                face: store::Face {
                    face_id: face_id.clone(),
                    source: row.source.clone(),
                    region: face.region,
                    manual: false,
                },
            },
        });
        if !reviewed
            && !face
                .proposal
                .as_ref()
                .is_some_and(|candidate| candidate.person_id.is_some())
        {
            if let Some(trust) = &face.trust_evidence {
                unnamed.insert(face_id.clone(), trust);
            }
        }
    }
    if unnamed.is_empty() {
        return Ok(Vec::new());
    }
    let image = inference::review_image(host, &row.source.asset, row.item_revision)?;
    let detected = models.engine.analyze(&image.raster).map_err(|error| {
        SbError::new(
            ErrorCode::NotReady,
            format!("Facial group review stopped ({}).", error.code()),
        )
    })?;
    let (observed, coverage) = observations(detected, image.raster.dimensions());
    let (faces, held) = associate(&row.source, &anchors, observed, coverage)?;
    if !coverage || !held.is_empty() {
        return Err(store::conflict());
    }
    Ok(faces
        .into_iter()
        .filter_map(|face| {
            let face_id = face.observation.face_id?;
            let trust = unnamed.get(&face_id)?;
            Some(UnnamedFace {
                item_id: row.source.asset.clone(),
                content: row.source.content.clone(),
                face_id,
                region: face.observation.region.bounds(),
                families: trust.capture_families.clone(),
                quality: trust.quality,
                embedding: face.embedding?,
            })
        })
        .collect())
}

#[derive(Deserialize)]
struct Acquisition {
    source_id: String,
    page_link: String,
}

fn capture_families(host: &Host, source: &store::Source) -> Result<Option<Vec<String>>, SbError> {
    const LIMIT: usize = 6;
    let rows: Vec<Acquisition> = read_store_rows(
        host.port(),
        "SELECT source_id, page_link FROM sb_fetched WHERE scrape_id = $hash AND state = 'registered'
         AND how = 'stored' AND <string>item_id = <string>$item LIMIT 7;",
        json!({"hash": source.content, "item": source.asset}),
    )?;
    if rows.is_empty() || rows.len() > LIMIT {
        return Ok(None);
    }
    let mut families = std::collections::BTreeSet::from([source.content.clone()]);
    for row in rows {
        let Ok(page) = tauri::Url::parse(&row.page_link) else {
            return Ok(None);
        };
        if row.source_id.is_empty()
            || !matches!(page.scheme(), "http" | "https")
            || page.host().is_none()
        {
            return Ok(None);
        }
        // A shared acquisition source or page is not independent support.
        let origin = format!("sourcebook-acquisition:{}", row.source_id);
        let page = format!(
            "sourcebook-page:{}{}",
            page.origin().ascii_serialization(),
            page.path()
        );
        families.insert(hex::encode(Sha256::digest(origin)));
        families.insert(hex::encode(Sha256::digest(page)));
    }
    Ok(Some(families.into_iter().collect()))
}

fn add_trust_evidence(
    faces: &mut [ObservedFace],
    families: Option<&[String]>,
    dimensions: (u32, u32),
) {
    let Some(families) = families else { return };
    for face in faces {
        let [_, _, w, h] = face.observation.region.bounds();
        let short_side = (w * dimensions.0 as f32).min(h * dimensions.1 as f32);
        if short_side < 112.0 || face.embedding.is_none() {
            continue;
        }
        if let (Some(pose), Some(quality)) = (face.pose, face.observation.quality) {
            face.observation.trust_evidence = Some(store::ObservationTrust {
                capture_families: families.to_vec(),
                pose,
                quality,
            });
        }
    }
}

fn observations(
    detected: Vec<FaceObservation>,
    dimensions: (u32, u32),
) -> (Vec<ObservedFace>, bool) {
    let count = detected.len();
    let faces = detected
        .into_iter()
        .filter_map(|face| {
            let region = normalized_box(face.face.bbox, dimensions)?;
            let quality = (0.0..=1.0)
                .contains(&face.face.score)
                .then_some(face.face.score);
            let (reason, embedding, pose) = match face.outcome {
                FaceOutcome::DetectorOnly => ("detector_only", None, None),
                FaceOutcome::Rejected(FaceRejection::Embedding(_)) => {
                    ("embedding_failed", None, None)
                }
                FaceOutcome::Rejected(FaceRejection::Geometry(_)) => {
                    ("invalid_geometry", None, None)
                }
                FaceOutcome::Embedded(values) => (
                    "competition_insufficient",
                    Some(values),
                    pose(&face.face.landmarks),
                ),
            };
            Some(ObservedFace {
                observation: store::Observation {
                    observation_id: Uuid::new_v4().to_string(),
                    face_id: None,
                    region,
                    quality,
                    proposal: Some(blocked(reason)),
                    trust_evidence: None,
                },
                embedding,
                pose,
            })
        })
        .collect::<Vec<_>>();
    let complete = faces.len() == count;
    (faces, complete)
}

fn pose(landmarks: &[[f32; 2]; 5]) -> Option<store::ExemplarPose> {
    if !landmarks
        .iter()
        .flatten()
        .all(|coordinate| coordinate.is_finite())
    {
        return None;
    }
    let (bucket, _) = facial_kit::detection::yaw_bucket(landmarks);
    match bucket {
        "frontal" => Some(store::ExemplarPose::Frontal),
        "quarter" => Some(store::ExemplarPose::Quarter),
        "profile" => Some(store::ExemplarPose::Profile),
        _ => None,
    }
}

fn blocked(reason: &str) -> store::Proposal {
    store::Proposal {
        person_id: None,
        look_id: None,
        exemplar_ids: Vec::new(),
        competitor_person_id: None,
        reason: reason.into(),
    }
}

fn normalized_box(bounds: [f32; 4], (width, height): (u32, u32)) -> Option<store::FaceRegion> {
    let [x, y, w, h] = bounds;
    if width == 0
        || height == 0
        || !bounds.iter().all(|value| value.is_finite())
        || w <= 0.0
        || h <= 0.0
    {
        return None;
    }
    let width = width as f32;
    let height = height as f32;
    let left = (x / width).clamp(0.0, 1.0);
    let top = (y / height).clamp(0.0, 1.0);
    let right = ((x + w) / width).clamp(0.0, 1.0);
    let bottom = ((y + h) / height).clamp(0.0, 1.0);
    store::FaceRegion::new([left, top, right - left, bottom - top]).ok()
}

fn associate(
    source: &store::Source,
    rows: &[store::Record],
    mut observed: Vec<ObservedFace>,
    complete: bool,
) -> Result<(Vec<ObservedFace>, Vec<String>), SbError> {
    let stamp = SourceStamp {
        workspace_id: &source.workspace,
        asset_id: &source.asset,
        content_revision: &source.content,
    };
    let mut anchors = Vec::new();
    let mut manual = BTreeSet::new();
    let mut retired = BTreeMap::new();
    for row in rows {
        let store::Fact::Face { face } = &row.fact else {
            continue;
        };
        if face.source != *source || row.workspace != source.workspace {
            return Err(store::conflict());
        }
        let region = Region::new(face.region.bounds()).map_err(|_| store::conflict())?;
        if !row.active {
            if retired
                .insert(exact_bounds(region), face.face_id.as_str())
                .is_some()
            {
                return Err(store::conflict());
            }
            continue;
        }
        if face.manual {
            manual.insert(face.face_id.as_str());
        }
        anchors.push(FaceLineage {
            face: FaceStamp {
                face_id: &face.face_id,
                source: stamp,
                revision: row.rev,
            },
            region,
        });
    }

    let regions = observed
        .iter()
        .map(|face| {
            Region::new(face.observation.region.bounds())
                .map(|region| AnalysisRegion {
                    observation_id: &face.observation.observation_id,
                    source: stamp,
                    region,
                })
                .map_err(|_| store::conflict())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let coverage = if complete {
        RebindCoverage::Complete
    } else {
        RebindCoverage::Incomplete
    };
    let outcomes = rebind_reviewed(stamp, &anchors, &regions, LINEAGE_MIN_IOU, coverage)
        .map_err(|_| store::conflict())?;
    let mut bound = BTreeMap::new();
    let mut held = Vec::new();
    for outcome in outcomes {
        match outcome {
            RebindOutcome::Rebind {
                face,
                observation_id,
            } => {
                bound.insert(observation_id.to_owned(), face.face_id.to_owned());
            }
            RebindOutcome::Hold {
                face,
                reason: RebindHold::Missing,
            } if manual.contains(face.face_id) => {}
            RebindOutcome::Hold { face, .. } => held.push(face.face_id.to_owned()),
        }
    }
    // Undo retains the unique exact region key. Reuse its ID for an unresolved
    // observation so a later explicit review can revive the same row by revision.
    let mut retired_matches: BTreeMap<_, Option<&str>> = BTreeMap::new();
    for region in &regions {
        if let Some(face_id) = retired.get(&exact_bounds(region.region)) {
            retired_matches
                .entry(*face_id)
                .and_modify(|matched| *matched = None)
                .or_insert(Some(region.observation_id));
        }
    }
    let mut provisional: BTreeMap<_, _> = retired_matches
        .into_iter()
        .filter_map(|(face_id, observed_id)| {
            observed_id.map(|id| (id.to_owned(), face_id.to_owned()))
        })
        .collect();
    for face in &mut observed {
        let observation = &mut face.observation;
        observation.face_id = bound.remove(&observation.observation_id);
        if observation.face_id.is_none() {
            if let Some(retired_id) = provisional.remove(&observation.observation_id) {
                observation.observation_id = retired_id;
            }
        }
    }
    Ok((observed, held))
}

fn exact_bounds(region: Region) -> [u32; 4] {
    region
        .bounds()
        .map(|value| if value == 0.0 { 0 } else { value.to_bits() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> store::Source {
        store::Source {
            workspace: "workspace".into(),
            asset: "registered-image".into(),
            content: "a".repeat(64),
        }
    }

    fn anchor(source: &store::Source, id: &str, bounds: [f32; 4], active: bool) -> store::Record {
        store::Record {
            workspace: source.workspace.clone(),
            rev: if active { 1 } else { 2 },
            active,
            fact: store::Fact::Face {
                face: store::Face {
                    face_id: id.into(),
                    source: source.clone(),
                    region: store::FaceRegion::new(bounds).unwrap(),
                    manual: false,
                },
            },
        }
    }

    fn detected(id: &str, bounds: [f32; 4]) -> ObservedFace {
        ObservedFace {
            observation: store::Observation {
                observation_id: id.into(),
                face_id: None,
                region: store::FaceRegion::new(bounds).unwrap(),
                quality: None,
                proposal: None,
                trust_evidence: None,
            },
            embedding: None,
            pose: None,
        }
    }

    #[test]
    fn wp0390_reanalysis_reuses_only_the_exact_inactive_region() {
        let source = source();
        let region = [0x3e56a3d1, 0x3eafcbf6, 0x3da863b2, 0x3e122cb6].map(f32::from_bits);
        let old_id = "70c8af27-88b3-40d4-99de-36d46bd84420";
        let rows = [anchor(&source, old_id, region, false)];
        let mut shifted = region;
        shifted[0] = shifted[0].next_up();
        let (faces, held) = associate(
            &source,
            &rows,
            vec![detected("new-id", region), detected("shifted-id", shifted)],
            true,
        )
        .unwrap();
        assert!(held.is_empty());
        assert_eq!(faces[0].observation.observation_id, old_id);
        assert_eq!(faces[0].observation.face_id, None);
        assert_eq!(faces[1].observation.observation_id, "shifted-id");
        assert_eq!(faces[1].observation.face_id, None);
        assert_eq!(rows[0].rev, 2);
        assert!(!rows[0].active);

        let (duplicates, _) = associate(
            &source,
            &rows,
            vec![detected("first", region), detected("second", region)],
            true,
        )
        .unwrap();
        assert_eq!(duplicates[0].observation.observation_id, "first");
        assert_eq!(duplicates[1].observation.observation_id, "second");
    }

    #[test]
    fn wp0390_retired_region_reuse_respects_active_bindings_and_holds() {
        let source = source();
        let left = [0.05, 0.1, 0.18, 0.18];
        let right = [0.43, 0.4, 0.25, 0.25];
        let rows = [
            anchor(&source, "left-active", [0.051, 0.1, 0.18, 0.18], true),
            anchor(&source, "left-retired", left, false),
            anchor(&source, "right-active", [0.40, 0.4, 0.25, 0.25], true),
            anchor(&source, "right-retired", right, false),
        ];
        let (faces, held) = associate(
            &source,
            &rows,
            vec![
                detected("left-observation", left),
                detected("right-observation", right),
                detected("right-rival", [0.39, 0.4, 0.25, 0.25]),
            ],
            true,
        )
        .unwrap();
        assert_eq!(held, ["right-active"]);
        assert_eq!(faces[0].observation.face_id.as_deref(), Some("left-active"));
        assert_eq!(faces[0].observation.observation_id, "left-observation");
        assert_eq!(faces[1].observation.face_id, None);
        assert_eq!(faces[1].observation.observation_id, "right-retired");
        assert_eq!(faces[2].observation.observation_id, "right-rival");
    }

    fn reference(face_id: &str, person: &str, family: &str, axis: usize) -> Reference {
        let mut embedding = vec![0.0; DIMENSION];
        embedding[axis] = 1.0;
        Reference {
            face_id: face_id.into(),
            person_id: person.into(),
            look_id: format!("{person}-look"),
            families: vec![family.into()],
            embedding,
        }
    }

    #[test]
    fn wp0390_suggestion_needs_a_rival_and_separate_supporting_acquisition() {
        let policy = inference::ReviewPolicy {
            minimum_quality: 0.7,
            minimum_similarity: 0.8,
            minimum_margin: 0.05,
            minimum_independent_exemplars: 2,
        };
        let mut entries = vec![
            reference("a", "target", "first", 0),
            reference("b", "target", "first", 0),
        ];
        let query = entries[0].embedding.clone();
        let rank = |entries: &[Reference]| {
            score(
                "model",
                &query,
                Some(0.9),
                policy,
                entries,
                &BTreeSet::new(),
            )
        };
        assert_eq!(rank(&entries).reason, "competition_insufficient");
        entries.push(reference("r", "rival", "rival-acquisition", 1));
        assert_eq!(rank(&entries).reason, "support_insufficient");
        entries.push(reference("c", "target", "other", 0));
        let proposal = rank(&entries);
        assert_eq!(proposal.reason, "suggested");
        assert_eq!(proposal.person_id.as_deref(), Some("target"));
        assert_eq!(proposal.look_id.as_deref(), Some("target-look"));
        assert_eq!(proposal.competitor_person_id.as_deref(), Some("rival"));
        assert_eq!(proposal.exemplar_ids, ["a", "c"]);
    }

    #[test]
    fn wp0390_regions_clip_to_the_upright_raster_and_drop_invalid_geometry() {
        assert_eq!(
            normalized_box([-10.0, 40.0, 60.0, 20.0], (100, 50))
                .unwrap()
                .bounds(),
            [0.0, 0.8, 0.5, 0.2_f32.next_down()]
        );
        assert!(normalized_box([0.0, 50.0, 20.0, 1.0], (100, 50)).is_none());
        assert!(normalized_box([0.0, f32::NAN, 1.0, 1.0], (100, 50)).is_none());
    }
}

pub(super) fn analyze(host: &Host, item_id: &str, item_revision: u64) -> Result<(), SbError> {
    let _lane = acquire()?;
    let trial = inference::review_store()?;
    let (analysis, expected_rev, _original) = prepare(host, &trial, item_id, item_revision, None, &mut GalleryCache::default())?;
    store::save_analysis(host.port(), &analysis, expected_rev)?;
    Ok(())
}

pub(in super::super) fn prepare(
    host: &Host,
    trial: &SurrealTrial,
    item_id: &str,
    item_revision: u64,
    models: Option<&inference::ReviewModels>,
    cache: &mut GalleryCache,
) -> Result<(store::Analysis, u64, std::fs::File), SbError> {
    let port = host.port();
    let row = store::source_row(port, item_id)?;
    if row.item_revision != item_revision {
        return Err(store::conflict());
    }
    let prior = store::read_analysis(port, &row.source)?;
    let gallery_revision = store::gallery_revision(port, &row.source.workspace)?;
    let image = inference::review_image_in_store(host, trial, item_id, item_revision)?;
    if image.content_revision != row.source.content || image.item_revision != row.item_revision {
        return Err(store::conflict());
    }
    let loaded;
    let models = match models {
        Some(models) => models,
        None => {
            loaded = inference::review_models(host.frame_paths())?;
            &loaded
        }
    };
    let detected = models.engine.analyze(&image.raster).map_err(|error| {
        SbError::new(
            ErrorCode::NotReady,
            format!("Facial analysis stopped ({}).", error.code()),
        )
    })?;
    if detected.len() > store::MAX_ANALYSIS_FACES {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            "Too many face regions to review in one image.",
        ));
    }
    let dimensions = image.raster.dimensions();
    let (observed, coverage_complete) = observations(detected, dimensions);
    let families = capture_families(host, &row.source)?;
    let current = store::source_row(port, item_id)?;
    if row.source != current.source || row.item_revision != current.item_revision {
        return Err(store::conflict());
    }
    let (anchors, next) = store::list(
        port,
        &row.source.workspace,
        store::ListScope::Source(&row.source),
        "",
        200,
    )?;
    if next.is_some() {
        return Err(SbError::new(
            ErrorCode::TooLarge,
            "Review the existing face records before reanalysis.",
        ));
    }
    let (mut measured, held_face_ids) =
        associate(&row.source, &anchors, observed, coverage_complete)?;
    let coverage_complete = coverage_complete && held_face_ids.is_empty();
    add_trust_evidence(&mut measured, families.as_deref(), dimensions);
    cache.for_revision(gallery_revision);
    identify(
        host,
        trial,
        &row.source,
        models,
        &anchors,
        families.as_deref(),
        &mut measured,
        cache,
    )?;
    let active = inference::review_profile(host.frame_paths())?;
    if active.generation != models.generation || active.policy_revision != models.policy_revision {
        return Err(store::conflict());
    }
    let faces = measured.into_iter().map(|face| face.observation).collect();
    Ok((
        store::Analysis {
            source: row.source,
            scope_revision: row.item_revision,
            gallery_revision,
            policy_revision: models.policy_revision.clone(),
            index_watermark: gallery_revision.to_string(),
            model_generation: models.generation.clone(),
            coverage_complete,
            held_face_ids,
            faces,
        },
        prior.map_or(0, |row| row.rev),
        image.original,
    ))
}
