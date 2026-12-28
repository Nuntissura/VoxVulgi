//! Freeze all affected Person facts for merge and the exact selected faces for split.

use std::collections::BTreeSet;

use facial_kit::review as kit;
use voxvulgi_sourcebook_host::{Host, SbError};

use super::{
    conflict,
    face::{decision_changes, existing_change, person_record, withdraw, FaceData},
    review_error, store, Pending, Result, SelectedFace,
};
use store::{Change, Fact};

pub(super) fn merge_people(
    host: &Host,
    workspace: &str,
    from: &str,
    into: &str,
) -> Result<Pending> {
    if from == into {
        return Err(SbError::invalid_input(
            "Choose two different People to merge.",
        ));
    }
    let gallery_revision = store::gallery_revision(host.port(), workspace)?;
    let old = person_record(host, workspace, from)?;
    let target = person_record(host, workspace, into)?;
    let (
        Fact::Person {
            subject_id: old_subject,
            ..
        },
        Fact::Person {
            subject_id: target_subject,
            name: target_name,
            ..
        },
    ) = (&old.fact, &target.fact)
    else {
        return Err(conflict());
    };
    if old_subject.is_some() && target_subject.is_some() && old_subject != target_subject {
        return Err(SbError::invalid_input("These People map to different Sourcebook subjects. Resolve the mappings before merging."));
    }

    let (members, next) = store::list(
        host.port(),
        workspace,
        store::ListScope::PersonFacts(from),
        "",
        store::MAX_MUTATIONS as u32,
    )?;
    if next.is_some() {
        return Err(SbError::invalid_input(
            "This merge exceeds the bounded review limit. Split selected faces before merging.",
        ));
    }
    let mut changes = vec![withdraw(&old)];
    if target_subject.is_none() && old_subject.is_some() {
        changes.push(existing_change(
            Some(&target),
            Fact::Person {
                person_id: into.to_owned(),
                name: target_name.clone(),
                subject_id: old_subject.clone(),
            },
            true,
        ));
    }
    for member in &members {
        match &member.fact {
            Fact::Look { look_id, name, .. } => changes.push(existing_change(
                Some(member),
                Fact::Look {
                    look_id: look_id.clone(),
                    person_id: into.to_owned(),
                    name: name.clone(),
                },
                true,
            )),
            Fact::Placement {
                face_id, look_id, ..
            } => {
                let face = FaceData::for_anchor(host, workspace, face_id, None)?;
                if face.active_record("placement") != Some(member) {
                    return Err(conflict());
                }
                changes.extend(transfer(
                    &face,
                    from,
                    into,
                    look_id.as_deref(),
                    kit::IdentityTransfer::Merge,
                )?);
            }
            Fact::Negative { face_id, .. } => {
                let face = FaceData::for_anchor(host, workspace, face_id, None)?;
                if face
                    .state()?
                    .assignment
                    .is_some_and(|assignment| assignment.placement.person_id() == into)
                    || !face.rows.contains(member)
                {
                    return Err(SbError::invalid_input(
                        "Resolve the conflicting face and Person exclusion before merging.",
                    ));
                }
                let moved = Fact::Negative {
                    face_id: face_id.clone(),
                    person_id: into.to_owned(),
                };
                let prior = face.rows.iter().find(|row| row.fact == moved);
                if !prior.is_some_and(|row| row.active) {
                    changes.push(existing_change(prior, moved, true));
                }
                changes.push(withdraw(member));
            }
            _ => return Err(conflict()),
        }
        if changes.len() > store::MAX_MUTATIONS {
            return Err(SbError::invalid_input(
                "This merge exceeds the bounded review limit.",
            ));
        }
    }
    Ok(Pending {
        changes,
        gallery_revision: Some(gallery_revision),
        ..Pending::default()
    })
}

pub(super) fn split_faces(
    host: &Host,
    workspace: &str,
    from: &str,
    into: &str,
    faces: &[SelectedFace],
) -> Result<Pending> {
    if from == into || faces.is_empty() || faces.len() > store::MAX_MUTATIONS {
        return Err(SbError::invalid_input(
            "Choose two different People and 1 to 50 faces to split.",
        ));
    }
    let gallery_revision = store::gallery_revision(host.port(), workspace)?;
    person_record(host, workspace, from)?;
    person_record(host, workspace, into)?;
    let mut seen = BTreeSet::new();
    let mut changes = Vec::new();
    for selected in faces {
        if !seen.insert(&selected.face_id) {
            return Err(SbError::invalid_input("Choose each face once for a split."));
        }
        let face = FaceData::for_anchor(
            host,
            workspace,
            &selected.face_id,
            Some(selected.face_revision),
        )?;
        changes.extend(transfer(
            &face,
            from,
            into,
            None,
            kit::IdentityTransfer::Split,
        )?);
        if changes.len() > store::MAX_MUTATIONS {
            return Err(SbError::invalid_input("Choose fewer faces for this split."));
        }
    }
    Ok(Pending {
        changes,
        gallery_revision: Some(gallery_revision),
        ..Pending::default()
    })
}

fn transfer(
    face: &FaceData,
    from: &str,
    into: &str,
    look: Option<&str>,
    kind: kit::IdentityTransfer,
) -> Result<Vec<Change>> {
    let before = face.state()?;
    let target = kit::Placement::new(
        into,
        look.map(|look_id| kit::LookRef {
            look_id,
            person_id: into,
        }),
    )
    .map_err(review_error)?;
    let plan =
        kit::plan_identity_transfer(before, before.face, from, target, kind, &face.negatives())
            .map_err(review_error)?;
    let mut changes = decision_changes(face, &plan);
    if kind == kit::IdentityTransfer::Merge {
        if let Some(trust) = face.active_record("trusted") {
            // Reparenting updates the assignment revision recorded by authorization.
            changes.push(withdraw(trust));
        }
    }
    Ok(changes)
}
