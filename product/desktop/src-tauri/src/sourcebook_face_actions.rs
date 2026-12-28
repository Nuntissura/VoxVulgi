//! Exact, attributed Sourcebook previews for operator-confirmed Facial facts.

use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use facial_kit::review as kit;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;
use voxvulgi_sourcebook_host::{CommandRequest, ErrorCode, Host, SbError, Surface};

use super::super::sourcebook_facial_inference as inference;
use super::{parse, store};
use store::{Change, Fact, Record, SourceRow};

#[path = "sourcebook_face_actions/face.rs"]
mod face;
#[path = "sourcebook_face_actions/identity.rs"]
mod identity;
#[path = "sourcebook_face_actions/trust.rs"]
mod trust;

use self::{face::plan_changes, trust::restore_trust_fence};

const PREVIEW_LIMIT: usize = 64;
const PREVIEW_LIFETIME: Duration = Duration::from_secs(300);
static PREVIEWS: Mutex<BTreeMap<String, Preview>> = Mutex::new(BTreeMap::new());

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewInput {
    item_id: String,
    expected_item_revision: u64,
    action: Action,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyInput {
    preview_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectedFace {
    face_id: String,
    face_revision: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    ManualFace {
        region: [f32; 4],
    },
    CreatePerson {
        label: String,
        subject_id: Option<String>,
    },
    MapSubject {
        person_id: String,
        subject_id: Option<String>,
    },
    CreateLook {
        person_id: String,
        label: String,
    },
    Place {
        face_id: String,
        face_revision: u64,
        person_id: String,
        look_id: Option<String>,
    },
    Same {
        face_id: String,
        face_revision: u64,
        person_id: String,
    },
    Different {
        face_id: String,
        face_revision: u64,
        person_id: String,
    },
    NotSure {
        face_id: String,
        face_revision: u64,
        person_id: String,
    },
    ThisIsNot {
        face_id: String,
        face_revision: u64,
        person_id: String,
    },
    RemoveAssignment {
        face_id: String,
        face_revision: u64,
        person_id: String,
    },
    MergePeople {
        from_person_id: String,
        into_person_id: String,
    },
    SplitFaces {
        from_person_id: String,
        into_person_id: String,
        faces: Vec<SelectedFace>,
    },
    AuthorizeExemplar {
        face_id: String,
        face_revision: u64,
    },
    RemoveExemplar {
        face_id: String,
        face_revision: u64,
    },
    Undo {
        operation_id: String,
        facts: Option<Vec<String>>,
    },
}

impl Action {
    fn verifies_live_image(&self) -> bool {
        matches!(
            self,
            Self::ManualFace { .. }
                | Self::Place { .. }
                | Self::Same { .. }
                | Self::Different { .. }
                | Self::NotSure { .. }
                | Self::ThisIsNot { .. }
                | Self::RemoveAssignment { .. }
                | Self::AuthorizeExemplar { .. }
        )
    }
}

#[derive(Clone)]
struct Preview {
    created: Instant,
    actor: String,
    actor_verified: bool,
    surface: Surface,
    source: SourceRow,
    operation_id: Option<Uuid>,
    verify_live_image: bool,
    model_profile: Option<ModelProfile>,
    request: store::ReviewRequest,
}

#[derive(Clone)]
struct ModelProfile {
    generation: String,
    policy_revision: String,
}

impl From<&store::AnalysisRow> for ModelProfile {
    fn from(row: &store::AnalysisRow) -> Self {
        Self {
            generation: row.analysis.model_generation.clone(),
            policy_revision: row.analysis.policy_revision.clone(),
        }
    }
}

#[derive(Serialize)]
struct Affected {
    kind: &'static str,
    id: String,
    summary: &'static str,
}

type Result<T> = std::result::Result<T, SbError>;

fn conflict() -> SbError {
    store::conflict()
}

fn busy() -> SbError {
    SbError::new(ErrorCode::Busy, "Face review is busy. Try again.")
}

fn review_error(error: kit::ReviewError) -> SbError {
    SbError::invalid_input(error.to_string())
}

pub(super) fn face_revision(rows: &[Record], analysis_revision: u64) -> Result<u64> {
    rows.iter().try_fold(analysis_revision, |revision, row| {
        revision.checked_add(row.rev).ok_or_else(conflict)
    })
}

pub(super) fn preview(host: &Host, request: &CommandRequest) -> Result<Value> {
    let input: PreviewInput = parse(&request.input)?;
    let source = store::source_row(host.port(), &input.item_id)?;
    if source.item_revision != input.expected_item_revision {
        return Err(conflict());
    }
    let verify_live_image = input.action.verifies_live_image();
    if verify_live_image {
        verify_original(host, &source)?;
    }

    let preview_id = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let (review, affected, model_profile) = prepare(host, &source, input.action, &preview_id)?;
    let mut previews = PREVIEWS.lock().map_err(|_| busy())?;
    previews.retain(|_, preview| preview.created.elapsed() < PREVIEW_LIFETIME);
    if previews.len() >= PREVIEW_LIMIT {
        return Err(busy());
    }
    previews.insert(
        preview_id.clone(),
        Preview {
            created: Instant::now(),
            actor: request.actor.clone(),
            actor_verified: request.actor_verified,
            surface: request.surface,
            source,
            operation_id: None,
            verify_live_image,
            model_profile,
            request: review,
        },
    );
    Ok(json!({"preview_id":preview_id,"affected":affected}))
}

pub(super) fn apply(host: &Host, request: &CommandRequest) -> Result<Value> {
    let input: ApplyInput = parse(&request.input)?;
    let id = input.preview_id;
    if !store::is_digest(&id) {
        return Err(SbError::invalid_input(
            "Use the ID returned by the face review preview.",
        ));
    }
    let operation = request
        .operation_id
        .as_deref()
        .map(uuid)
        .transpose()?
        .ok_or_else(|| SbError::invalid_input("Apply the preview with an operation UUID."))?;
    let operation_id = operation.to_string();
    let workspace = store::workspace(host.port())?;
    if let Some(receipt) = store::read_receipt(host.port(), &workspace, &operation_id)? {
        return reconcile_receipt(receipt, request, &id, &operation_id);
    }

    let prepared = {
        let mut previews = PREVIEWS.lock().map_err(|_| busy())?;
        previews.retain(|_, preview| preview.created.elapsed() < PREVIEW_LIFETIME);
        previews
            .get_mut(&id)
            .map(|preview| {
                preview.claim(&workspace, request, operation)?;
                Ok::<_, SbError>(preview.clone())
            })
            .transpose()?
    };
    let Some(prepared) = prepared else {
        return match store::read_receipt(host.port(), &workspace, &operation_id)? {
            Some(receipt) => reconcile_receipt(receipt, request, &id, &operation_id),
            None => Err(SbError::invalid_input(
                "The face preview expired. Preview the action again.",
            )),
        };
    };
    if store::source_row(host.port(), &prepared.source.source.asset)? != prepared.source {
        return Err(conflict());
    }
    if prepared.verify_live_image {
        verify_original(host, &prepared.source)?;
    }
    if let Some(expected) = &prepared.model_profile {
        let current = inference::review_profile(host.frame_paths())?;
        if current.generation != expected.generation
            || current.policy_revision != expected.policy_revision
        {
            return Err(conflict());
        }
    }
    let receipt = host.save_face_review(
        &prepared.request,
        &operation_id,
        &request.actor,
        request.actor_verified,
        &request.cancel,
    )?;
    if let Ok(mut previews) = PREVIEWS.lock() {
        previews.remove(&id);
    }
    reconcile_receipt(receipt, request, &id, &operation_id)
}

fn verify_original(host: &Host, source: &SourceRow) -> Result<()> {
    inference::verify_review_original(host, &source.source.asset, source.item_revision)
}

impl Preview {
    fn claim(&mut self, workspace: &str, request: &CommandRequest, operation: Uuid) -> Result<()> {
        if self.actor != request.actor
            || self.actor_verified != request.actor_verified
            || self.surface != request.surface
            || self.source.source.workspace != workspace
        {
            return Err(SbError::new(
                ErrorCode::NotPermitted,
                "Apply your own preview in its original Sourcebook workspace.",
            ));
        }
        if self
            .operation_id
            .is_some_and(|existing| existing != operation)
        {
            return Err(operation_reused());
        }
        self.operation_id = Some(operation);
        Ok(())
    }
}

fn reconcile_receipt(
    receipt: store::Receipt,
    request: &CommandRequest,
    preview_id: &str,
    operation_id: &str,
) -> Result<Value> {
    if receipt.preview_id.as_deref() != Some(preview_id)
        || receipt.operation_id != operation_id
        || receipt.actor != request.actor
        || receipt.actor_verified != request.actor_verified
    {
        return Err(operation_reused());
    }
    serde_json::to_value(receipt).map_err(|_| {
        SbError::new(
            ErrorCode::StoreRefused,
            "The face review receipt is unreadable.",
        )
    })
}

fn operation_reused() -> SbError {
    SbError::new(
        ErrorCode::OperationReused,
        "This operation UUID belongs to another face review request.",
    )
}

fn uuid(value: &str) -> Result<Uuid> {
    Uuid::parse_str(value).map_err(|_| SbError::invalid_input("Use a face review UUID."))
}

#[derive(Default)]
struct Pending {
    changes: Vec<Change>,
    analysis_revision: Option<u64>,
    gallery_revision: Option<u64>,
    model_profile: Option<ModelProfile>,
}

fn prepare(
    host: &Host,
    source: &SourceRow,
    action: Action,
    id: &str,
) -> Result<(store::ReviewRequest, Vec<Affected>, Option<ModelProfile>)> {
    let workspace = source.source.workspace.clone();
    let mut fence = store::ReviewFence {
        source_row: Some(source.clone()),
        analysis_revision: None,
        gallery_revision: None,
        preview_id: id.to_owned(),
    };
    if let Action::Undo {
        operation_id,
        facts,
    } = action
    {
        let operation_id = uuid(&operation_id)?.to_string();
        let receipt = store::read_receipt(host.port(), &workspace, &operation_id)?
            .ok_or_else(|| SbError::invalid_input("Choose an existing face review operation."))?;
        let facts =
            facts.unwrap_or_else(|| receipt.facts.iter().map(|fact| fact.key.clone()).collect());
        let changes = store::undo_preview(host.port(), &workspace, &operation_id, &facts)?;
        let profile = restore_trust_fence(host, source, &changes, &mut fence)?;
        return Ok((
            store::ReviewRequest::UndoChecked {
                workspace,
                prior_operation_id: operation_id,
                facts,
                fence,
            },
            changes.iter().map(affected).collect(),
            profile,
        ));
    }

    let pending = plan_changes(host, source, action)?;
    if pending.changes.is_empty() || pending.changes.len() > store::MAX_MUTATIONS {
        return Err(SbError::invalid_input(
            "Choose a face review action with 1 to 50 affected facts.",
        ));
    }
    fence.analysis_revision = pending.analysis_revision;
    fence.gallery_revision = pending.gallery_revision;
    let affected = pending.changes.iter().map(affected).collect();
    Ok((
        store::ReviewRequest::ApplyChecked {
            workspace,
            changes: pending.changes,
            fence,
        },
        affected,
        pending.model_profile,
    ))
}

fn affected(change: &Change) -> Affected {
    let (kind, summary) = match (&change.fact, change.active) {
        (Fact::Face { .. }, true) => ("face", "Keep this region as a reviewed face"),
        (Fact::Face { .. }, false) => ("face", "Withdraw this face region"),
        (
            Fact::Person {
                subject_id: Some(_),
                ..
            },
            true,
        ) => (
            "person",
            "Save this Person with the selected Sourcebook subject",
        ),
        (Fact::Person { .. }, true) => ("person", "Save this Person"),
        (Fact::Person { .. }, false) => ("person", "Retire this Person"),
        (Fact::Look { .. }, true) => ("look", "Save this Look for the selected Person"),
        (Fact::Look { .. }, false) => ("look", "Retire this Look"),
        (Fact::Placement { .. }, true) => (
            "placement",
            "Confirm the selected Person and Look for this face",
        ),
        (Fact::Placement { .. }, false) => {
            ("placement", "Withdraw the confirmed identity for this face")
        }
        (Fact::Disposition { .. }, true) => ("disposition", "Save the current face review state"),
        (Fact::Disposition { .. }, false) => {
            ("disposition", "Clear the previous face review state")
        }
        (Fact::Negative { .. }, true) => {
            ("negative", "Record that this face and Person are different")
        }
        (Fact::Negative { .. }, false) => ("negative", "Withdraw this scoped identity exclusion"),
        (Fact::Trusted { .. }, true) => (
            "trusted",
            "Authorize this confirmed face as a trusted exemplar",
        ),
        (Fact::Trusted { .. }, false) => ("trusted", "Withdraw this exemplar authorization"),
    };
    Affected {
        kind,
        id: change.fact.key(),
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxvulgi_sourcebook_host::CancelFlag;

    fn request(actor: &str, surface: Surface) -> CommandRequest {
        CommandRequest {
            command: "sourcebook.facial.review.apply".into(),
            input: Value::Null,
            operation_id: None,
            actor: actor.to_owned(),
            actor_verified: matches!(surface, Surface::Window),
            surface,
            cancel: CancelFlag::new(),
        }
    }

    fn current_source() -> SourceRow {
        SourceRow {
            source: store::Source {
                workspace: "workspace".into(),
                asset: "registered-item".into(),
                content: "a".repeat(64),
            },
            item_revision: 10,
        }
    }

    #[test]
    fn preview_accepts_only_original_actor_workspace_surface_and_operation() {
        let actor = request("reviewer", Surface::Bridge);
        let original = Uuid::new_v4();
        let mut preview = Preview {
            created: Instant::now(),
            actor: actor.actor.clone(),
            actor_verified: actor.actor_verified,
            surface: actor.surface,
            source: current_source(),
            operation_id: None,
            verify_live_image: false,
            model_profile: None,
            request: store::ReviewRequest::Apply {
                workspace: "workspace".into(),
                changes: vec![],
            },
        };
        assert_eq!(
            preview
                .claim("elsewhere", &actor, original)
                .unwrap_err()
                .code,
            ErrorCode::NotPermitted
        );
        let other_surface = request("reviewer", Surface::Window);
        assert_eq!(
            preview
                .claim("workspace", &other_surface, original)
                .unwrap_err()
                .code,
            ErrorCode::NotPermitted
        );
        let other_actor = request("another-reviewer", Surface::Bridge);
        assert_eq!(
            preview
                .claim("workspace", &other_actor, original)
                .unwrap_err()
                .code,
            ErrorCode::NotPermitted
        );
        preview.claim("workspace", &actor, original).unwrap();
        preview.claim("workspace", &actor, original).unwrap();
        assert_eq!(
            preview
                .claim("workspace", &actor, Uuid::new_v4())
                .unwrap_err()
                .code,
            ErrorCode::OperationReused
        );
    }

    #[test]
    fn durable_receipt_is_reconciled_without_a_preview_cache_entry() {
        let actor = request("reviewer", Surface::Bridge);
        let preview = "d".repeat(64);
        let operation = Uuid::new_v4().to_string();
        let receipt = store::Receipt {
            operation_id: operation.clone(),
            actor: actor.actor.clone(),
            actor_verified: false,
            applied_at_ms: 10,
            undo_of: None,
            preview_id: Some(preview.clone()),
            facts: vec![],
        };
        assert_eq!(
            reconcile_receipt(receipt.clone(), &actor, &preview, &operation).unwrap()
                ["operation_id"],
            operation
        );
        assert_eq!(
            reconcile_receipt(receipt.clone(), &actor, &"e".repeat(64), &operation)
                .unwrap_err()
                .code,
            ErrorCode::OperationReused
        );
        assert_eq!(
            reconcile_receipt(
                receipt.clone(),
                &actor,
                &preview,
                &Uuid::new_v4().to_string()
            )
            .unwrap_err()
            .code,
            ErrorCode::OperationReused
        );
        assert_eq!(
            reconcile_receipt(
                receipt,
                &request("reviewer", Surface::Window),
                &preview,
                &operation
            )
            .unwrap_err()
            .code,
            ErrorCode::OperationReused
        );
    }

    #[test]
    fn face_revision_tracks_projection_and_tombstone_updates() {
        let mut row = Record {
            workspace: "workspace".into(),
            rev: 5,
            active: true,
            fact: Fact::Negative {
                face_id: "face".into(),
                person_id: "person".into(),
            },
        };
        assert_eq!(face_revision(&[row.clone()], 3).unwrap(), 8);
        row.rev += 1;
        row.active = false;
        assert_eq!(face_revision(&[row.clone()], 3).unwrap(), 9);
        assert_eq!(face_revision(&[row.clone()], 4).unwrap(), 10);
        assert_eq!(
            face_revision(&[row], u64::MAX).unwrap_err().code,
            ErrorCode::RevConflict
        );
    }
}
