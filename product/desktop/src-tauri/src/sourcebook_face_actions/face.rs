//! Plan explicit edits to the selected face and its current review evidence.

use std::collections::BTreeSet;

use facial_kit::review as kit;
use uuid::Uuid;
use voxvulgi_sourcebook_host::{Host, SbError};

use super::{
    conflict, face_revision,
    identity::{merge_people, split_faces},
    inference, review_error, store,
    trust::authorize_exemplar,
    Action, ModelProfile, Pending, Result,
};
use store::{AssignmentOrigin, Change, Fact, Record, SourceRow};

fn label_checked(mut label: String) -> Result<String> {
    label = label.trim().to_owned();
    if label.is_empty() || label.chars().count() > 160 || label.chars().any(char::is_control) {
        return Err(SbError::invalid_input(
            "Enter a nonempty name of up to 160 characters.",
        ));
    }
    Ok(label)
}

fn check_subject(host: &Host, subject: Option<&str>) -> Result<()> {
    subject.map_or(Ok(()), |id| store::check_person_subject(host.port(), id))
}

fn read_record(host: &Host, workspace: &str, key: String) -> Result<Option<Record>> {
    let keys = BTreeSet::from([key.clone()]);
    Ok(store::read_records(host.port(), workspace, &keys)?.remove(&key))
}

pub(super) fn person_record(host: &Host, workspace: &str, person: &str) -> Result<Record> {
    read_record(host, workspace, format!("person.{person}"))?
        .filter(|record| {
            record.active
                && matches!(&record.fact, Fact::Person { person_id, .. } if person_id == person)
        })
        .ok_or_else(|| SbError::invalid_input("Choose an existing active Person."))
}

pub(super) fn existing_change(existing: Option<&Record>, fact: Fact, active: bool) -> Change {
    Change {
        expected_rev: existing.map_or(0, |row| row.rev),
        active,
        fact,
    }
}

pub(super) fn withdraw(existing: &Record) -> Change {
    existing_change(Some(existing), existing.fact.clone(), false)
}

pub(super) fn plan_changes(host: &Host, source: &SourceRow, action: Action) -> Result<Pending> {
    let workspace = &source.source.workspace;
    let single = |fact| {
        Ok(Pending {
            changes: vec![existing_change(None, fact, true)],
            ..Pending::default()
        })
    };
    match action {
        Action::ManualFace { region } => {
            let region = kit::Region::new(region).map_err(review_error)?;
            single(Fact::Face {
                face: store::Face {
                    face_id: Uuid::new_v4().to_string(),
                    source: source.source.clone(),
                    region: store::FaceRegion::new(region.bounds())?,
                    manual: true,
                },
            })
        }
        Action::CreatePerson { label, subject_id } => {
            check_subject(host, subject_id.as_deref())?;
            single(Fact::Person {
                person_id: Uuid::new_v4().to_string(),
                name: label_checked(label)?,
                subject_id,
            })
        }
        Action::MapSubject {
            person_id,
            subject_id,
        } => {
            check_subject(host, subject_id.as_deref())?;
            let person = person_record(host, workspace, &person_id)?;
            let Fact::Person {
                name,
                subject_id: old_subject,
                ..
            } = &person.fact
            else {
                return Err(conflict());
            };
            if old_subject == &subject_id {
                return Err(SbError::invalid_input(
                    "This Person already has the selected subject mapping.",
                ));
            }
            Ok(Pending {
                changes: vec![existing_change(
                    Some(&person),
                    Fact::Person {
                        person_id,
                        name: name.clone(),
                        subject_id,
                    },
                    true,
                )],
                ..Pending::default()
            })
        }
        Action::CreateLook { person_id, label } => {
            person_record(host, workspace, &person_id)?;
            single(Fact::Look {
                look_id: Uuid::new_v4().to_string(),
                person_id,
                name: label_checked(label)?,
            })
        }
        other => plan_face_changes(host, source, other),
    }
}

fn plan_face_changes(host: &Host, source: &SourceRow, action: Action) -> Result<Pending> {
    let workspace = &source.source.workspace;
    match action {
        Action::Place {
            face_id,
            face_revision,
            person_id,
            look_id,
        } => correct(
            host,
            source,
            &face_id,
            face_revision,
            Correction::Place(&person_id, look_id.as_deref()),
        ),
        Action::Same {
            face_id,
            face_revision,
            person_id,
        } => correct(
            host,
            source,
            &face_id,
            face_revision,
            Correction::Same(&person_id),
        ),
        Action::Different {
            face_id,
            face_revision,
            person_id,
        } => correct(
            host,
            source,
            &face_id,
            face_revision,
            Correction::Different(&person_id),
        ),
        Action::NotSure {
            face_id,
            face_revision,
            person_id,
        } => correct(
            host,
            source,
            &face_id,
            face_revision,
            Correction::NotSure(&person_id),
        ),
        Action::ThisIsNot {
            face_id,
            face_revision,
            person_id,
        } => correct(
            host,
            source,
            &face_id,
            face_revision,
            Correction::ThisIsNot(&person_id),
        ),
        Action::RemoveAssignment {
            face_id,
            face_revision,
            person_id,
        } => correct(
            host,
            source,
            &face_id,
            face_revision,
            Correction::RemoveAssignment(&person_id),
        ),
        Action::MergePeople {
            from_person_id,
            into_person_id,
        } => merge_people(host, workspace, &from_person_id, &into_person_id),
        Action::SplitFaces {
            from_person_id,
            into_person_id,
            faces,
        } => split_faces(host, workspace, &from_person_id, &into_person_id, &faces),
        Action::AuthorizeExemplar {
            face_id,
            face_revision,
        } => authorize_exemplar(host, source, &face_id, face_revision),
        Action::RemoveExemplar {
            face_id,
            face_revision,
        } => {
            let face = FaceData::load(host, source, &face_id, Some(face_revision))?;
            let trust = face.active_record("trusted").ok_or_else(conflict)?;
            Ok(Pending {
                changes: vec![withdraw(trust)],
                ..Pending::default()
            })
        }
        _ => Err(conflict()),
    }
}

pub(super) struct FaceData {
    source: store::Source,
    pub(super) face_id: String,
    revision: u64,
    pub(super) rows: Vec<Record>,
    projection: Option<store::AnalysisRow>,
}

impl FaceData {
    pub(super) fn load(
        host: &Host,
        source: &SourceRow,
        id: &str,
        expected: Option<u64>,
    ) -> Result<Self> {
        let rows = store::face_facts(host.port(), &source.source, id)?;
        let projection = store::read_analysis(host.port(), &source.source)?;
        let revision = face_revision(&rows, projection.as_ref().map_or(0, |row| row.rev))?;
        if expected.is_some_and(|expected| expected != revision) {
            return Err(conflict());
        }
        let facial = Self {
            source: source.source.clone(),
            face_id: id.to_owned(),
            revision,
            rows,
            projection,
        };
        if facial.active_record("face").is_none() && facial.observation().is_none() {
            return Err(SbError::invalid_input(
                "Reload the current source and select an available face.",
            ));
        }
        Ok(facial)
    }

    pub(super) fn for_anchor(
        host: &Host,
        workspace: &str,
        id: &str,
        expected: Option<u64>,
    ) -> Result<Self> {
        let row = read_record(host, workspace, format!("face.{id}"))?
            .filter(|row| row.active)
            .ok_or_else(conflict)?;
        let Fact::Face { face } = row.fact else {
            return Err(conflict());
        };
        let source = store::source_row(host.port(), &face.source.asset)?;
        if source.source != face.source {
            return Err(conflict());
        }
        Self::load(host, &source, id, expected)
    }

    pub(super) fn stamp(&self) -> kit::FaceStamp<'_> {
        kit::FaceStamp {
            face_id: &self.face_id,
            revision: self.revision,
            source: kit::SourceStamp {
                workspace_id: &self.source.workspace,
                asset_id: &self.source.asset,
                content_revision: &self.source.content,
            },
        }
    }

    pub(super) fn record(&self, prefix: &str) -> Option<&Record> {
        let key = format!("{prefix}.{}", self.face_id);
        self.rows.iter().find(|row| row.fact.key() == key)
    }

    pub(super) fn active_record(&self, prefix: &str) -> Option<&Record> {
        self.record(prefix).filter(|row| row.active)
    }

    pub(super) fn observation(&self) -> Option<&store::Observation> {
        let projection = &self.projection.as_ref()?.analysis;
        if projection.held_face_ids.contains(&self.face_id) {
            return None;
        }
        projection
            .faces
            .iter()
            .find(|row| row.face_id.as_deref().unwrap_or(&row.observation_id) == self.face_id)
    }

    fn ensure_anchor(&self, changes: &mut Vec<Change>) -> Result<()> {
        if self.active_record("face").is_some() {
            return Ok(());
        }
        let observation = self.observation().ok_or_else(conflict)?;
        let previous = self.record("face");
        let fact = previous
            .map(|row| row.fact.clone())
            .unwrap_or_else(|| Fact::Face {
                face: store::Face {
                    face_id: self.face_id.clone(),
                    source: self.source.clone(),
                    region: observation.region,
                    manual: false,
                },
            });
        changes.push(existing_change(previous, fact, true));
        Ok(())
    }

    pub(super) fn state(&self) -> Result<kit::FaceState<'_>> {
        let assignment = self
            .active_record("placement")
            .map(|row| to_assignment(&row.fact))
            .transpose()?;
        let disposition = match self.active_record("disposition").map(|row| &row.fact) {
            Some(Fact::Disposition {
                disposition: store::Disposition::Ignore,
                ..
            }) => Some(kit::Disposition::Ignore),
            Some(Fact::Disposition {
                disposition: store::Disposition::NotAFace,
                ..
            }) => Some(kit::Disposition::NotAFace),
            _ => None,
        };
        Ok(kit::FaceState {
            face: self.stamp(),
            assignment,
            disposition,
        })
    }

    pub(super) fn negatives(&self) -> Vec<kit::ScopedNegative<'_>> {
        self.rows
            .iter()
            .filter_map(|row| match &row.fact {
                Fact::Negative { person_id, .. } if row.active => Some(kit::ScopedNegative {
                    face: self.stamp().identity(),
                    person_id,
                }),
                _ => None,
            })
            .collect()
    }
}

pub(super) fn to_assignment(fact: &Fact) -> Result<kit::Assignment<'_>> {
    let Fact::Placement {
        person_id,
        look_id,
        origin,
        ..
    } = fact
    else {
        return Err(conflict());
    };
    let look = look_id
        .as_deref()
        .map(|look_id| kit::LookRef { look_id, person_id });
    let placement = kit::Placement::new(person_id, look).map_err(review_error)?;
    let origin = match origin {
        AssignmentOrigin::Individual => kit::AssignmentOrigin::Individual,
        AssignmentOrigin::Group => kit::AssignmentOrigin::Group,
    };
    Ok(kit::Assignment { placement, origin })
}

#[derive(Clone, Copy)]
enum Correction<'a> {
    Place(&'a str, Option<&'a str>),
    Same(&'a str),
    Different(&'a str),
    NotSure(&'a str),
    ThisIsNot(&'a str),
    RemoveAssignment(&'a str),
}

impl<'a> Correction<'a> {
    fn person(self) -> &'a str {
        match self {
            Self::Place(id, _)
            | Self::Same(id)
            | Self::Different(id)
            | Self::NotSure(id)
            | Self::ThisIsNot(id)
            | Self::RemoveAssignment(id) => id,
        }
    }

    fn requires_candidate(self) -> bool {
        matches!(self, Self::Same(_) | Self::Different(_) | Self::NotSure(_))
    }
}

fn correct(
    host: &Host,
    source: &SourceRow,
    id: &str,
    expected: u64,
    correction: Correction<'_>,
) -> Result<Pending> {
    let face = FaceData::load(host, source, id, Some(expected))?;
    let person = correction.person();
    person_record(host, &source.source.workspace, person)?;
    let before = face.state()?;
    let projected = if correction.requires_candidate() || face.active_record("face").is_none() {
        Some(current_projection(host, source, &face)?)
    } else {
        None
    };
    let fence = projected.map_or(
        kit::CandidateFence {
            face: before.face,
            scope_revision: source.item_revision,
            gallery_revision: 0,
            policy_revision: "manual",
            index_watermark: "manual",
        },
        |row| kit::CandidateFence {
            face: before.face,
            scope_revision: row.analysis.scope_revision,
            gallery_revision: row.analysis.gallery_revision,
            policy_revision: &row.analysis.policy_revision,
            index_watermark: &row.analysis.index_watermark,
        },
    );
    let candidate = projected
        .and_then(|_| face.observation())
        .and_then(|row| row.proposal.as_ref())
        .filter(|proposal| proposal.reason == "suggested")
        .and_then(|proposal| proposal.person_id.as_deref())
        .map(|person_id| kit::Candidate { person_id, fence });
    let action = match correction {
        Correction::Place(person, look) => kit::ReviewAction::Assign {
            placement: explicit_placement(host, &source.source.workspace, person, look)?,
            origin: kit::ReviewOrigin::Individual,
        },
        Correction::Same(person) => kit::ReviewAction::Same(person),
        Correction::Different(person) => kit::ReviewAction::Different(person),
        Correction::NotSure(person) => kit::ReviewAction::NotSure(person),
        Correction::ThisIsNot(person) => kit::ReviewAction::ThisIsNot(person),
        Correction::RemoveAssignment(person) => kit::ReviewAction::RemoveAssignment(person),
    };
    let plan = kit::plan_review(before, fence, candidate, action, &face.negatives())
        .map_err(review_error)?;
    let mut changes = decision_changes(&face, &plan);
    if matches!(correction, Correction::NotSure(_)) {
        let prior = face.record("disposition");
        let disposition = Fact::Disposition {
            face_id: id.to_owned(),
            disposition: store::Disposition::NotSure,
        };
        if !prior.is_some_and(|row| row.active && row.fact == disposition) {
            changes.push(existing_change(prior, disposition, true));
        }
    } else if let Some(disposition) = face.active_record("disposition").filter(|row| {
        matches!(
            row.fact,
            Fact::Disposition {
                disposition: store::Disposition::NotSure,
                ..
            }
        )
    }) {
        changes.push(withdraw(disposition));
    }
    if !changes.is_empty() {
        face.ensure_anchor(&mut changes)?;
    }
    Ok(Pending {
        changes,
        analysis_revision: face.projection.as_ref().map(|row| row.rev),
        gallery_revision: projected.map(|row| row.analysis.gallery_revision),
        model_profile: projected.map(ModelProfile::from),
    })
}

fn explicit_placement<'a>(
    host: &Host,
    workspace: &str,
    person: &'a str,
    look: Option<&'a str>,
) -> Result<kit::Placement<'a>> {
    if let Some(look) = look {
        let current = read_record(host, workspace, format!("look.{look}"))?;
        if !current.is_some_and(|row| {
            row.active
                && matches!(&row.fact,
                    Fact::Look { look_id, person_id, .. } if look_id == look && person_id == person
                )
        }) {
            return Err(SbError::invalid_input(
                "Choose an existing Look belonging to the selected Person.",
            ));
        }
    }
    kit::Placement::new(
        person,
        look.map(|look_id| kit::LookRef {
            look_id,
            person_id: person,
        }),
    )
    .map_err(review_error)
}

pub(super) fn current_projection<'a>(
    host: &Host,
    source: &SourceRow,
    face: &'a FaceData,
) -> Result<&'a store::AnalysisRow> {
    let row = face.projection.as_ref().ok_or_else(conflict)?;
    let profile = inference::review_profile(host.frame_paths())?;
    let gallery = store::gallery_revision(host.port(), &source.source.workspace)?;
    let analysis = &row.analysis;
    if analysis.source != source.source
        || analysis.scope_revision != source.item_revision
        || analysis.gallery_revision != gallery
        || analysis.index_watermark != gallery.to_string()
        || analysis.model_generation != profile.generation
        || analysis.policy_revision != profile.policy_revision
        || face.observation().is_none()
    {
        return Err(conflict());
    }
    Ok(row)
}

pub(super) fn decision_changes(face: &FaceData, plan: &kit::ReviewPlan<'_>) -> Vec<Change> {
    let mut changes = Vec::new();
    if plan.before.assignment != plan.after.assignment {
        let prior = face.record("placement");
        if let Some(assignment) = plan.after.assignment {
            let origin = if assignment.origin == kit::AssignmentOrigin::Group {
                AssignmentOrigin::Group
            } else {
                AssignmentOrigin::Individual
            };
            let fact = Fact::Placement {
                face_id: face.face_id.clone(),
                person_id: assignment.placement.person_id().to_owned(),
                look_id: assignment.placement.look_id().map(str::to_owned),
                origin,
            };
            changes.push(existing_change(prior, fact, true));
        } else if let Some(prior) = prior {
            changes.push(withdraw(prior));
        }
    }
    if let Some(negative) = plan.add_negative {
        let fact = Fact::Negative {
            face_id: face.face_id.clone(),
            person_id: negative.person_id.to_owned(),
        };
        let prior = face.rows.iter().find(|row| row.fact == fact);
        changes.push(existing_change(prior, fact, true));
    }
    if plan.remove_trusted {
        if let Some(prior) = face.active_record("trusted") {
            changes.push(withdraw(prior));
        }
    }
    changes
}
