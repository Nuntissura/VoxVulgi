//! Exact, bounded unnamed-group review for an explicit selection of stills.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use facial_kit::{
    embedding::{Embedding, DIMENSION},
    grouping::{cluster_unnamed_conservative, ClusterCandidate},
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_sourcebook_host::{ErrorCode, Host, SbError};

use super::{super::sourcebook_facial_inference as inference, analysis, parse, store};

const MAX_SELECTED_IMAGES: usize = 16;
const MAX_FACES: usize = 256;
const MIN_FAMILIES: usize = 3;
const MIN_QUALITY: f32 = 0.70;
const MIN_SIMILARITY: f32 = 0.60;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    item_ids: Vec<String>,
}

pub(super) fn review(host: &Host, input: &Value) -> Result<Value, SbError> {
    let request: Request = parse(input)?;
    let item_count = request.item_ids.len();
    if !(MIN_FAMILIES..=MAX_SELECTED_IMAGES).contains(&item_count)
        || request.item_ids.iter().collect::<BTreeSet<_>>().len() != item_count
    {
        return Err(SbError::invalid_input(
            "Choose 3 to 16 distinct registered images for unnamed review.",
        ));
    }

    let _lane = analysis::acquire()?;
    let models = inference::review_models(host.frame_paths())?;
    let port = host.port();
    let workspace = store::workspace(port)?;
    let gallery = store::gallery_revision(port, &workspace)?;
    let mut excluded = Vec::new();
    let mut included = Vec::new();
    let mut candidates = Vec::new();
    for item_id in &request.item_ids {
        let row = store::source_row(port, item_id)?;
        let Some(saved) = store::read_analysis(port, &row.source)? else {
            excluded.push(json!({"item_id":item_id, "reason":"analysis_required"}));
            continue;
        };
        let current = saved.analysis.coverage_complete
            && saved.analysis.scope_revision == row.item_revision
            && saved.analysis.gallery_revision == gallery
            && saved.analysis.model_generation == models.generation
            && saved.analysis.policy_revision == models.policy_revision
            && saved.analysis.index_watermark == gallery.to_string();
        if !current {
            excluded.push(json!({"item_id":item_id, "reason":"analysis_stale_or_incomplete"}));
            continue;
        }
        let faces = analysis::unnamed_faces(host, &row, &saved, &models)?;
        candidates.extend(faces);
        included.push((row, saved.rev));
        if candidates.len() > MAX_FACES {
            return Err(SbError::new(
                ErrorCode::TooLarge,
                "Narrow the unnamed review selection to 256 faces.",
            ));
        }
    }
    let incomplete = !excluded.is_empty();
    let groups = if incomplete {
        Vec::new()
    } else {
        groups(&models.generation, &candidates)?
    };
    if store::gallery_revision(port, &workspace)? != gallery {
        return Err(store::conflict());
    }
    let configured = inference::review_profile(host.frame_paths())?;
    if configured.generation != models.generation
        || configured.policy_revision != models.policy_revision
    {
        return Err(store::conflict());
    }
    for (row, revision) in &included {
        if store::source_row(port, &row.source.asset)? != *row
            || store::read_analysis(port, &row.source)?.map(|analysis| analysis.rev)
                != Some(*revision)
        {
            return Err(store::conflict());
        }
    }
    Ok(json!({
        "status": if incomplete {"incomplete"} else {"ready"},
        "item_count": item_count, "evaluated_items": included.len(),
        "excluded": excluded, "groups": groups,
    }))
}

fn family_labels(faces: &[analysis::UnnamedFace]) -> Vec<String> {
    let mut families = BTreeMap::new();
    let mut roots: Vec<_> = (0..faces.len()).collect();
    fn root(roots: &[usize], mut index: usize) -> usize {
        while roots[index] != index {
            index = roots[index];
        }
        index
    }
    for (index, face) in faces.iter().enumerate() {
        for family in &face.families {
            let other = *families.entry(family).or_insert(index);
            let a = root(&roots, index);
            let b = root(&roots, other);
            roots[a.max(b)] = a.min(b);
        }
    }
    (0..faces.len())
        .map(|index| faces[root(&roots, index)].face_id.clone())
        .collect()
}

fn groups(generation: &str, faces: &[analysis::UnnamedFace]) -> Result<Vec<Value>, SbError> {
    let families = family_labels(faces);
    let candidates: Vec<_> = faces
        .iter()
        .zip(&families)
        .map(|(face, family)| ClusterCandidate {
            observation_id: &face.face_id,
            duplicate_family_id: family,
            quality: face.quality,
            operator_confirmed: false,
            vector: Embedding {
                generation,
                dimension: DIMENSION,
                values: &face.embedding,
            },
        })
        .collect();
    let mut cannot_links = HashSet::new();
    for (index, face) in faces.iter().enumerate() {
        for other in &faces[index + 1..] {
            if face.item_id == other.item_id || face.content == other.content {
                cannot_links.insert((face.face_id.as_str(), other.face_id.as_str()));
            }
        }
    }
    let membership = cluster_unnamed_conservative(
        &candidates,
        MIN_SIMILARITY,
        MIN_QUALITY,
        MIN_FAMILIES,
        &cannot_links,
    )
    .map_err(|error| {
        SbError::new(
            ErrorCode::StoreRefused,
            format!("Facial could not evaluate unnamed groups ({error})."),
        )
    })?;
    let mut groups = BTreeMap::<usize, Vec<&analysis::UnnamedFace>>::new();
    for (face, group) in faces.iter().zip(membership) {
        if let Some(group) = group {
            groups.entry(group).or_default().push(face);
        }
    }
    Ok(groups
        .into_values()
        .map(|mut members| {
            members.sort_by(|a, b| a.face_id.cmp(&b.face_id));
            let mut stamp = Sha256::new();
            stamp.update(generation.as_bytes());
            let rows: Vec<_> = members
                .iter()
                .map(|face| {
                    stamp.update(face.face_id.as_bytes());
                    stamp.update(face.content.as_bytes());
                    json!({"item_id":face.item_id,"face_id":face.face_id,"source_revision":face.content,"region":face.region})
                })
                .collect();
            json!({"group_id":hex::encode(stamp.finalize()), "members":rows})
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, source: &str, families: &[&str]) -> analysis::UnnamedFace {
        let mut embedding = vec![0.0; DIMENSION];
        embedding[0] = 1.0;
        analysis::UnnamedFace {
            item_id: source.into(),
            content: source.into(),
            face_id: id.into(),
            region: [0.1, 0.1, 0.2, 0.2],
            families: families.iter().map(|family| (*family).to_owned()).collect(),
            quality: 0.9,
            embedding,
        }
    }

    #[test]
    fn wp0390_unnamed_groups_require_three_distinct_acquisitions_and_scenes() {
        let mut faces = [
            candidate("a", "one", &["first", "same-page"]),
            candidate("b", "two", &["second", "same-page"]),
            candidate("c", "three", &["third"]),
        ];
        assert!(groups("generation", &faces).unwrap().is_empty());
        faces[1] = candidate("b", "one", &["independent"]);
        assert!(groups("generation", &faces).unwrap().is_empty());
        faces[1] = candidate("b", "two", &["independent"]);
        let groups = groups("generation", &faces).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["members"].as_array().unwrap().len(), 3);
    }
}
