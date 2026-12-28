//! Eligibility and inverse checks for separately authorized trusted exemplars.

use std::collections::BTreeSet;

use facial_kit::review as kit;
use voxvulgi_sourcebook_host::{ErrorCode, Host, SbError};

use super::{
    conflict,
    face::{current_projection, existing_change, to_assignment, FaceData},
    review_error, store, ModelProfile, Pending, Result,
};
use store::{AssignmentOrigin, Change, Fact, SourceRow};

pub(super) fn restore_trust_fence(
    host: &Host,
    source: &SourceRow,
    changes: &[Change],
    fence: &mut store::ReviewFence,
) -> Result<Option<ModelProfile>> {
    let mut profile = None;
    let mut looks = BTreeSet::new();
    for change in changes.iter().filter(|change| change.active) {
        let Fact::Trusted {
            face_id,
            look_id,
            generation,
            authorization,
        } = &change.fact
        else {
            continue;
        };
        let auth = authorization.as_ref().ok_or_else(|| {
            SbError::invalid_input("This earlier authorization has no verified exemplar evidence. Reauthorize the face separately.")
        })?;
        if !looks.insert(look_id) {
            return Err(SbError::invalid_input(
                "Restore one trusted exemplar per Look at a time.",
            ));
        }
        let face = FaceData::load(host, source, face_id, None).map_err(|error| {
            if error.code == ErrorCode::InvalidInput {
                SbError::invalid_input(
                    "Restore this authorization while reviewing its current source image.",
                )
            } else {
                error
            }
        })?;
        let projection = current_projection(host, source, &face)?;
        let observation = face.observation().ok_or_else(conflict)?;
        let evidence = observation.trust_evidence.as_ref().ok_or_else(conflict)?;
        if projection.analysis.model_generation != *generation
            || evidence.quality != auth.quality
            || evidence.capture_families != auth.capture_families
            || evidence.pose != auth.pose
        {
            return Err(SbError::invalid_input("The exemplar evidence changed. Undo identity facts separately and review trust again."));
        }
        let mut state = face.state()?;
        if let Some(restore) = changes
            .iter()
            .find(|row| matches!(&row.fact, Fact::Placement { face_id: id, .. } if id == face_id))
        {
            state.assignment = if restore.active {
                Some(to_assignment(&restore.fact)?)
            } else {
                None
            };
        }
        if !state
            .assignment
            .is_some_and(|row| row.placement.look_id() == Some(look_id.as_str()))
        {
            return Err(conflict());
        }
        check_exemplar(
            host,
            &source.source.workspace,
            generation,
            look_id,
            state,
            &observation.observation_id,
            evidence,
        )?;
        fence.analysis_revision = Some(projection.rev);
        fence.gallery_revision = Some(projection.analysis.gallery_revision);
        profile = Some(ModelProfile::from(projection));
    }
    Ok(profile)
}

const TRUST_QUALITY_FLOOR: f32 = 0.70;
const TRUST_PER_LOOK: usize = 16;

struct PreviousAuthorization {
    face: FaceData,
    proof: store::TrustAuthorization,
}

pub(super) fn authorize_exemplar(
    host: &Host,
    source: &SourceRow,
    id: &str,
    expected: u64,
) -> Result<Pending> {
    let face = FaceData::load(host, source, id, Some(expected))?;
    let projection = current_projection(host, source, &face)?;
    let generation = &projection.analysis.model_generation;
    let observation = face.observation().ok_or_else(conflict)?;
    let quality = observation.trust_evidence.as_ref().ok_or_else(|| {
        SbError::invalid_input(
            "This face has no verified alignment, pose and acquisition evidence for trust.",
        )
    })?;
    let state = face.state()?;
    let assignment = state
        .assignment
        .filter(|row| row.origin == kit::AssignmentOrigin::Individual)
        .ok_or_else(|| {
            SbError::invalid_input(
                "Confirm the face individually in a named Look before authorizing it.",
            )
        })?;
    let look = assignment.placement.look_id().ok_or_else(|| {
        SbError::invalid_input("Confirm the face in a named Look before authorizing it.")
    })?;
    let placement = face.active_record("placement").ok_or_else(conflict)?;
    let prior = face.record("trusted");
    if prior.is_some_and(|row| row.active) {
        return Err(SbError::invalid_input(
            "This face already has an authorization. Withdraw it before authorizing it again.",
        ));
    }

    check_exemplar(
        host,
        &source.source.workspace,
        generation,
        look,
        state,
        &observation.observation_id,
        quality,
    )?;
    let proof = store::TrustAuthorization {
        capture_families: quality.capture_families.clone(),
        pose: quality.pose,
        quality: quality.quality,
        assignment_revision: placement.rev,
    };
    let fact = Fact::Trusted {
        face_id: id.to_owned(),
        look_id: look.to_owned(),
        generation: generation.clone(),
        authorization: Some(proof),
    };
    Ok(Pending {
        changes: vec![existing_change(prior, fact, true)],
        analysis_revision: Some(projection.rev),
        gallery_revision: Some(projection.analysis.gallery_revision),
        model_profile: Some(ModelProfile::from(projection)),
    })
}

fn check_exemplar(
    host: &Host,
    workspace: &str,
    generation: &str,
    look: &str,
    state: kit::FaceState<'_>,
    embedding_id: &str,
    quality: &store::ObservationTrust,
) -> Result<()> {
    let authorized = previous_authorizations(host, workspace, look, generation)?;
    let family_refs = authorized
        .iter()
        .map(|prior| {
            prior
                .proof
                .capture_families
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let existing = authorized
        .iter()
        .zip(&family_refs)
        .map(|(prior, families)| {
            let prior_face = &prior.face;
            Ok(kit::Exemplar {
                face: prior_face.stamp(),
                placement: prior_face
                    .state()?
                    .assignment
                    .ok_or_else(conflict)?
                    .placement,
                embedding_id: &prior_face.face_id,
                model_generation: generation,
                pose: kit_pose(prior.proof.pose),
                acquisition_families: families,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let current_families = quality
        .capture_families
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let evidence = kit::Exemplar {
        face: state.face,
        placement: state.assignment.ok_or_else(conflict)?.placement,
        embedding_id,
        model_generation: generation,
        pose: kit_pose(quality.pose),
        acquisition_families: &current_families,
    };
    let request = kit::ExemplarRequest {
        evidence,
        quality: quality.quality,
        alignment_valid: true,
    };
    let policy = kit::ExemplarPolicy {
        model_generation: generation,
        minimum_quality: TRUST_QUALITY_FLOOR,
        max_exemplars: TRUST_PER_LOOK,
        max_per_family: 1,
        max_per_pose: 1,
    };
    let approved = kit::authorize_exemplar(state, state.face, request, &existing, policy)
        .map_err(review_error)?;
    if !matches!(approved, kit::ExemplarChange::Add(_)) {
        return Err(conflict());
    }
    Ok(())
}

fn previous_authorizations(
    host: &Host,
    workspace: &str,
    look: &str,
    generation: &str,
) -> Result<Vec<PreviousAuthorization>> {
    let (rows, next) = store::list(
        host.port(),
        workspace,
        store::ListScope::TrustedLook(look),
        "",
        200,
    )?;
    if next.is_some() {
        return Err(SbError::invalid_input(
            "The authorized Look is too large to verify exemplar diversity.",
        ));
    }
    let mut previous = Vec::new();
    for row in rows {
        let Fact::Trusted {
            face_id,
            generation: prior_generation,
            authorization,
            ..
        } = row.fact
        else {
            return Err(conflict());
        };
        if prior_generation != generation {
            continue;
        }
        let proof = authorization.ok_or_else(conflict)?;
        let face = FaceData::for_anchor(host, workspace, &face_id, None)?;
        let current = face.active_record("placement").ok_or_else(conflict)?;
        if current.rev != proof.assignment_revision
            || !matches!(&current.fact, Fact::Placement { look_id: Some(id), origin: AssignmentOrigin::Individual, .. } if id == look)
        {
            return Err(conflict());
        }
        previous.push(PreviousAuthorization { face, proof });
    }
    Ok(previous)
}

fn kit_pose(pose: store::ExemplarPose) -> kit::Pose {
    match pose {
        store::ExemplarPose::Frontal => kit::Pose::Frontal,
        store::ExemplarPose::Quarter => kit::Pose::Quarter,
        store::ExemplarPose::Profile => kit::Pose::Profile,
    }
}
