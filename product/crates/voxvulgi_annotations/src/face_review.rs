//! WP-0390's Sourcebook-owned per-face records and pure revision-checked save plans.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use voxvulgi_kernel::{text::text, EntryDraft, EntryKind, ErrorCode, ItemId, SbError};

use crate::{check_chunk_bytes, draft, PlanOutcome, SaveContext, WritePlan};

pub const SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_face_review TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_face_analysis TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_review_asset ON sb_face_review FIELDS workspace, asset, content, row_key;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_review_person ON sb_face_review FIELDS workspace, person, fact_kind, row_key;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_review_kind ON sb_face_review FIELDS workspace, fact_kind, row_key;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_review_actor ON sb_face_review FIELDS workspace, fact_kind, actor_key, row_key;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_review_asset_actor ON sb_face_review FIELDS workspace, asset, fact_kind, actor_key, applied_at_ms;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_review_face ON sb_face_review FIELDS workspace, face;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_review_look ON sb_face_review FIELDS workspace, look;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_review_region ON sb_face_review FIELDS region_key UNIQUE;",
];

pub const MAX_MUTATIONS: usize = 50;
pub const MAX_ANALYSIS_FACES: usize = 100;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub workspace: String,
    pub asset: String,
    pub content: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRow {
    pub source: Source,
    pub item_revision: u64,
}

impl Source {
    pub fn validate(&self) -> Result<(), SbError> {
        if ItemId::is_valid(&self.workspace) && ItemId::is_valid(&self.asset) && is_digest(&self.content) {
            Ok(())
        } else {
            Err(SbError::invalid_input("Use a Sourcebook workspace, registered item and lowercase content SHA-256."))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FaceRegion([f32; 4]);

impl FaceRegion {
    /// Normalized x, y, width and height in the source raster.
    pub fn new(bounds: [f32; 4]) -> Result<Self, SbError> {
        let [x, y, w, h] = bounds;
        if !bounds.iter().all(|n| n.is_finite())
            || x < 0.0
            || y < 0.0
            || w <= 0.0
            || h <= 0.0
            || x + w > 1.0
            || y + h > 1.0
        {
            return Err(SbError::invalid_input("Use a finite face region within the source raster."));
        }
        Ok(Self(bounds.map(|x| if x == 0.0 { 0.0 } else { x })))
    }

    pub fn bounds(self) -> [f32; 4] {
        self.0
    }

    fn key(self, source: &Source) -> String {
        let [x, y, w, h] = self.0.map(|value| if value == 0.0 { 0 } else { value.to_bits() });
        format!("{}.{}.{}.{x:08x}{y:08x}{w:08x}{h:08x}", source.workspace, source.asset, source.content)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Face {
    pub face_id: String,
    pub source: Source,
    pub region: FaceRegion,
    pub manual: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentOrigin {
    Individual,
    Group,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    NotSure,
    Ignore,
    NotAFace,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExemplarPose {
    Frontal,
    Quarter,
    Profile,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationTrust {
    pub capture_families: Vec<String>,
    pub pose: ExemplarPose,
    pub quality: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustAuthorization {
    pub capture_families: Vec<String>,
    pub pose: ExemplarPose,
    pub quality: f32,
    pub assignment_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Fact {
    Face {
        face: Face,
    },
    Person {
        person_id: String,
        name: String,
        subject_id: Option<String>,
    },
    Look {
        look_id: String,
        person_id: String,
        name: String,
    },
    Placement {
        face_id: String,
        person_id: String,
        look_id: Option<String>,
        origin: AssignmentOrigin,
    },
    Disposition {
        face_id: String,
        disposition: Disposition,
    },
    Negative {
        face_id: String,
        person_id: String,
    },
    Trusted {
        face_id: String,
        look_id: String,
        generation: String,
        #[serde(default)]
        authorization: Option<TrustAuthorization>,
    },
}

impl Fact {
    pub fn key(&self) -> String {
        match self {
            Self::Face { face } => format!("face.{}", face.face_id),
            Self::Person { person_id, .. } => format!("person.{person_id}"),
            Self::Look { look_id, .. } => format!("look.{look_id}"),
            Self::Placement { face_id, .. } => format!("placement.{face_id}"),
            Self::Disposition { face_id, .. } => format!("disposition.{face_id}"),
            Self::Negative { face_id, person_id } => format!("negative.{face_id}.{person_id}"),
            Self::Trusted { face_id, .. } => format!("trusted.{face_id}"),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Face { .. } => "face",
            Self::Person { .. } => "person",
            Self::Look { .. } => "look",
            Self::Placement { .. } => "placement",
            Self::Disposition { .. } => "disposition",
            Self::Negative { .. } => "negative",
            Self::Trusted { .. } => "trusted",
        }
    }

    fn face_id(&self) -> Option<&str> {
        match self {
            Self::Face { face } => Some(&face.face_id),
            Self::Placement { face_id, .. }
            | Self::Disposition { face_id, .. }
            | Self::Negative { face_id, .. }
            | Self::Trusted { face_id, .. } => Some(face_id),
            _ => None,
        }
    }

    fn person_id(&self) -> Option<&str> {
        match self {
            Self::Person { person_id, .. }
            | Self::Look { person_id, .. }
            | Self::Placement { person_id, .. }
            | Self::Negative { person_id, .. } => Some(person_id),
            _ => None,
        }
    }

    fn look_id(&self) -> Option<&str> {
        match self {
            Self::Look { look_id, .. } | Self::Trusted { look_id, .. } => Some(look_id),
            Self::Placement { look_id, .. } => look_id.as_deref(),
            _ => None,
        }
    }

    fn validate(&self) -> Result<(), SbError> {
        for id in self.face_id().into_iter().chain(self.person_id()) {
            check_id(id)?;
        }
        match self {
            Self::Face { face } => {
                face.source.validate()?;
                FaceRegion::new(face.region.bounds())?;
            }
            Self::Person { name, subject_id, .. } => {
                check_name(name)?;
                if let Some(subject_id) = subject_id {
                    check_id(subject_id)?;
                }
            }
            Self::Look { look_id, name, .. } => {
                check_id(look_id)?;
                check_name(name)?;
            }
            Self::Placement { look_id: Some(look_id), .. } => check_id(look_id)?,
            Self::Trusted { look_id, generation, authorization, .. } => {
                check_id(look_id)?;
                if !is_digest(generation) {
                    return Err(SbError::invalid_input("Use the verified model generation SHA-256."));
                }
                if let Some(auth) = authorization {
                    if auth.assignment_revision == 0 {
                        return Err(conflict());
                    }
                    validate_trust_evidence(&auth.capture_families, auth.quality)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn dependencies(&self) -> Vec<String> {
        let face = self.face_id().filter(|_| !matches!(self, Self::Face { .. })).map(|id| format!("face.{id}"));
        let person = self.person_id().filter(|_| !matches!(self, Self::Person { .. })).map(|id| format!("person.{id}"));
        let look = match self {
            Self::Placement { look_id: Some(id), .. } | Self::Trusted { look_id: id, .. } => Some(format!("look.{id}")),
            _ => None,
        };
        let assigned = match self {
            Self::Trusted { face_id, .. } => Some(format!("placement.{face_id}")),
            _ => None,
        };
        [face, person, look, assigned].into_iter().flatten().collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub workspace: String,
    pub rev: u64,
    pub active: bool,
    pub fact: Fact,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub expected_rev: u64,
    pub active: bool,
    pub fact: Fact,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReviewRequest {
    Apply { workspace: String, changes: Vec<Change> },
    ApplyFenced { workspace: String, changes: Vec<Change>, fence: AnalysisFence },
    ApplyChecked { workspace: String, changes: Vec<Change>, fence: ReviewFence },
    Undo { workspace: String, prior_operation_id: String, facts: Vec<String> },
    UndoChecked { workspace: String, prior_operation_id: String, facts: Vec<String>, fence: ReviewFence },
}

impl ReviewRequest {
    pub fn workspace(&self) -> &str {
        match self {
            Self::Apply { workspace, .. }
            | Self::ApplyFenced { workspace, .. }
            | Self::ApplyChecked { workspace, .. }
            | Self::Undo { workspace, .. }
            | Self::UndoChecked { workspace, .. } => workspace,
        }
    }

    pub fn cost(&self) -> usize {
        match self {
            Self::Apply { changes, .. } | Self::ApplyFenced { changes, .. } | Self::ApplyChecked { changes, .. } => {
                changes.len()
            }
            Self::Undo { facts, .. } | Self::UndoChecked { facts, .. } => facts.len(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalysisFence {
    pub source: Source,
    pub analysis_revision: u64,
    pub gallery_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewFence {
    pub source_row: Option<SourceRow>,
    pub analysis_revision: Option<u64>,
    pub gallery_revision: Option<u64>,
    pub preview_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FactRevision {
    pub key: String,
    pub rev: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub operation_id: String,
    pub actor: String,
    pub actor_verified: bool,
    pub applied_at_ms: i64,
    pub undo_of: Option<String>,
    #[serde(default)]
    pub preview_id: Option<String>,
    pub facts: Vec<FactRevision>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Effect {
    key: String,
    before: Option<Record>,
    after: Record,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredOperation {
    pub workspace: String,
    pub input_hash: String,
    pub receipt: Receipt,
    effects: Vec<Effect>,
}

impl StoredOperation {
    pub fn replay(&self, workspace: &str, ctx: &SaveContext) -> Result<Receipt, SbError> {
        if self.workspace != workspace
            || self.input_hash != ctx.op_hash
            || self.receipt.operation_id != ctx.op_id
            || self.receipt.actor != ctx.actor
            || self.receipt.actor_verified != ctx.actor_verified
        {
            return Err(SbError::new(
                ErrorCode::OperationReused,
                "This operation ID belongs to another Facial review request.",
            ));
        }
        Ok(self.receipt.clone())
    }
}

pub fn receipt_key(operation_id: &str) -> String {
    format!("operation.{operation_id}")
}

pub fn analysis_key(source: &Source) -> String {
    format!("{}.{}.{}", source.workspace, source.asset, source.content)
}

pub fn gallery_key(workspace: &str) -> String {
    format!("gallery.{workspace}")
}

/// All direct keys needed for an apply. Undo reads the exact original receipt first.
pub fn wanted_keys(changes: &[Change]) -> BTreeSet<String> {
    changes
        .iter()
        .flat_map(|change| {
            std::iter::once(change.fact.key()).chain(change.fact.dependencies()).chain(related(&change.fact))
        })
        .collect()
}

pub fn undo_changes(
    workspace: &str,
    prior: &StoredOperation,
    fact_keys: &[String],
    current: &BTreeMap<String, Record>,
) -> Result<Vec<Change>, SbError> {
    if prior.workspace != workspace
        || fact_keys.is_empty()
        || fact_keys.len() > MAX_MUTATIONS
        || fact_keys.len() != fact_keys.iter().collect::<BTreeSet<_>>().len()
    {
        return Err(SbError::invalid_input("Choose distinct Facial facts from one operation in this workspace."));
    }
    let mut changes = fact_keys
        .iter()
        .map(|key| {
            let effect =
                prior.effects.iter().find(|effect| effect.key == *key).ok_or_else(|| {
                    SbError::invalid_input("A chosen Facial fact is absent from the original operation.")
                })?;
            let row = current.get(key).filter(|row| *row == &effect.after).ok_or_else(conflict)?;
            Ok(Change {
                expected_rev: row.rev,
                active: effect.before.as_ref().is_some_and(|before| before.active),
                fact: effect
                    .before
                    .as_ref()
                    .map(|before| before.fact.clone())
                    .unwrap_or_else(|| effect.after.fact.clone()),
            })
        })
        .collect::<Result<Vec<_>, SbError>>()?;
    let restored_placements: BTreeMap<_, _> = prior
        .effects
        .iter()
        .filter(|effect| fact_keys.contains(&effect.key))
        .filter_map(|effect| {
            let before = effect.before.as_ref().filter(|record| record.active)?;
            let Fact::Placement { face_id, look_id: Some(look), origin: AssignmentOrigin::Individual, .. } =
                &before.fact
            else {
                return None;
            };
            Some((face_id, (look, before.rev, effect.after.rev.checked_add(1)?)))
        })
        .collect();
    for change in changes.iter_mut().filter(|change| change.active) {
        let Fact::Trusted { face_id, look_id, authorization: Some(auth), .. } = &mut change.fact else {
            continue;
        };
        if let Some((look, before, restored)) = restored_placements.get(face_id) {
            if look_id.as_str() == look.as_str() && auth.assignment_revision == *before {
                auth.assignment_revision = *restored;
            }
        }
    }
    Ok(changes)
}

/// Build an atomic save over the affected facts, their read dependencies and a durable receipt.
pub fn plan_review(
    workspace: &str,
    changes: &[Change],
    current: &BTreeMap<String, Record>,
    undo_of: Option<&str>,
    fence: Option<&AnalysisFence>,
    review_fence: Option<&ReviewFence>,
    ctx: &SaveContext,
) -> Result<PlanOutcome, SbError> {
    check_id(workspace)?;
    if changes.is_empty() || changes.len() > MAX_MUTATIONS {
        return Err(SbError::invalid_input("Send 1 to 50 Facial changes."));
    }
    let mut effects = Vec::with_capacity(changes.len());
    let mut next = BTreeMap::new();
    let mut moved_looks = BTreeSet::new();
    for change in changes {
        change.fact.validate()?;
        let key = change.fact.key();
        let before = current.get(&key);
        if before.map_or(0, |row| row.rev) != change.expected_rev
            || before.is_some_and(|row| row.workspace != workspace)
        {
            return Err(conflict());
        }
        if !change.active && before.is_none() {
            return Err(SbError::invalid_input("Only an existing Facial fact can be withdrawn."));
        }
        if matches!(change.fact, Fact::Face { .. }) && before.is_some_and(|row| row.fact != change.fact) {
            return Err(SbError::invalid_input("A FaceId's original region and source are permanent."));
        }
        if let (Fact::Look { person_id, look_id, .. }, Some(Record { fact: Fact::Look { person_id: owner, .. }, .. })) =
            (&change.fact, before)
        {
            if person_id != owner {
                if review_fence.is_none() {
                    return Err(SbError::invalid_input("Move a Look through a checked identity transfer."));
                }
                moved_looks.insert(look_id.clone());
            }
        }
        let rev = change.expected_rev.checked_add(1).ok_or_else(conflict)?;
        let after = Record { workspace: workspace.to_owned(), rev, active: change.active, fact: change.fact.clone() };
        if next.insert(key.clone(), after.clone()).is_some() {
            return Err(SbError::invalid_input("Each Facial fact may change only once in an operation."));
        }
        effects.push(Effect { key, before: before.cloned(), after });
    }
    let lookup = |key: &str| next.get(key).or_else(|| current.get(key));
    let mut sources = BTreeSet::new();
    let mut subjects = BTreeSet::new();
    let mut guards = BTreeMap::new();
    let mut rows = Vec::with_capacity(effects.len() + 1);
    let mut entries = Vec::with_capacity(effects.len() + 1);
    for effect in &effects {
        let record = &effect.after;
        let fact = &record.fact;
        let tracked_face = match fact {
            Fact::Face { face } => Some(face),
            _ => fact.face_id().and_then(|id| lookup(&format!("face.{id}"))).and_then(|row| {
                if let Fact::Face { face } = &row.fact {
                    Some(face)
                } else {
                    None
                }
            }),
        };
        if fact.face_id().is_some() && tracked_face.is_none() {
            return Err(SbError::invalid_input("Reload the Facial source and face."));
        }
        if let Some(face) = tracked_face {
            if face.source.workspace != workspace {
                return Err(conflict());
            }
            sources.insert(face.source.clone());
        }
        for key in fact.dependencies() {
            let row = lookup(&key).filter(|row| row.workspace == workspace).ok_or_else(conflict)?;
            if record.active && !row.active {
                return Err(conflict());
            }
            if !next.contains_key(&key) {
                guards.insert(key, row.rev);
            }
        }
        for key in related(fact) {
            if !next.contains_key(&key) {
                guards.insert(key.clone(), current.get(&key).map_or(0, |row| row.rev));
            }
        }
        check_related(fact, record.active, &lookup)?;
        if record.active {
            check_ownership(fact, &lookup)?;
            if let Fact::Person { subject_id: Some(id), .. } = fact {
                subjects.insert(id.clone());
            }
        }
        let source = tracked_face.map(|face| &face.source);
        let region_key = match fact {
            Fact::Face { face } => Some(face.region.key(&face.source)),
            _ => None,
        };
        let value = json!(record);
        let mut projection = json!({
            "workspace": workspace, "asset": source.map(|s| &s.asset), "content": source.map(|s| &s.content),
            "fact_kind": fact.kind(), "person": fact.person_id(), "face": fact.face_id(), "look":fact.look_id(), "active": record.active,
        });
        if let Fact::Person { subject_id, name, .. } = fact {
            projection["display_name"] = text(name);
            projection["mapped_subject"] = json!(subject_id);
        }
        if let Fact::Look { name, .. } = fact {
            projection["display_name"] = text(name);
        }
        row(&mut rows, &mut entries, &effect.key, record.rev, value, projection, region_key, ctx);
    }
    if let Some(fence) = fence {
        fence.source.validate()?;
        if sources.len() != 1 || !sources.contains(&fence.source) {
            return Err(SbError::invalid_input("The Facial changes do not match the reviewed analysis source."));
        }
    }
    if let Some(checked) = review_fence {
        if !is_digest(&checked.preview_id) || (checked.analysis_revision.is_some() && checked.source_row.is_none()) {
            return Err(SbError::invalid_input("Use the exact Facial preview and source revision."));
        }
        if let Some(row) = &checked.source_row {
            row.source.validate()?;
            if row.source.workspace != workspace || row.item_revision == 0 {
                return Err(conflict());
            }
            sources.insert(row.source.clone());
        }
    }
    let retires = effects.iter().filter(|e| !e.after.active).collect::<Vec<_>>();
    let affected: Vec<_> = effects.iter().map(|e| e.key.clone()).collect();
    let retired_faces: Vec<_> = retires
        .iter()
        .filter_map(|e| match &e.after.fact {
            Fact::Face { face } => Some(face.face_id.clone()),
            _ => None,
        })
        .collect();
    let retired_people: Vec<_> = retires
        .iter()
        .filter_map(|e| match &e.after.fact {
            Fact::Person { person_id, .. } => Some(person_id.clone()),
            _ => None,
        })
        .collect();
    let retired_looks: Vec<_> = retires
        .iter()
        .filter_map(|e| match &e.after.fact {
            Fact::Look { look_id, .. } => Some(look_id.clone()),
            _ => None,
        })
        .collect();
    let gallery_changed =
        effects.iter().any(|e| matches!(e.after.fact, Fact::Person { .. } | Fact::Look { .. } | Fact::Trusted { .. }));
    let receipt = Receipt {
        operation_id: ctx.op_id.clone(),
        actor: ctx.actor.clone(),
        actor_verified: ctx.actor_verified,
        applied_at_ms: ctx.at_ms,
        undo_of: undo_of.map(str::to_owned),
        preview_id: review_fence.map(|fence| fence.preview_id.clone()),
        facts: effects.iter().map(|effect| FactRevision { key: effect.key.clone(), rev: effect.after.rev }).collect(),
    };
    let operation =
        StoredOperation { workspace: workspace.to_owned(), input_hash: ctx.op_hash.clone(), receipt, effects };
    let operation_key = receipt_key(&ctx.op_id);
    let receipt_source = review_fence
        .and_then(|fence| fence.source_row.as_ref())
        .map(|row| &row.source)
        .or_else(|| if sources.len() == 1 { sources.first() } else { None });
    row(
        &mut rows,
        &mut entries,
        &operation_key,
        1,
        json!(operation),
        json!({"workspace":workspace,"asset":receipt_source.map(|s|&s.asset),"fact_kind":"receipt",
            "actor_key":text(&ctx.actor),"applied_at_ms":ctx.at_ms,"active":true}),
        None,
        ctx,
    );
    check_chunk_bytes(&entries)?;
    let mut expected: Vec<_> = rows.iter().map(|(key, revision, _)| (key.clone(), *revision)).collect();
    expected.extend(guards.iter().map(|(key, rev)| (key.clone(), *rev)));
    expected.push(("workspace_and_sources".to_owned(), 1));
    let rows: Vec<_> =
        rows.into_iter().map(|(key, rev, fields)| json!({"key":key, "expected_rev":rev, "fields":fields})).collect();
    let guards: Vec<_> = guards.into_iter().map(|(key, rev)| json!({"key":key, "expected_rev":rev})).collect();
    let checked_source = review_fence.and_then(|checked| checked.source_row.as_ref());
    let analysis_source = fence.map(|f| &f.source).or_else(|| checked_source.map(|row| &row.source));
    let expected_analysis =
        fence.map(|f| f.analysis_revision).or_else(|| review_fence.and_then(|f| f.analysis_revision));
    let expected_gallery = fence.map(|f| f.gallery_revision).or_else(|| review_fence.and_then(|f| f.gallery_revision));
    Ok(PlanOutcome::Planned(WritePlan {
        entries,
        commit_sql: COMMIT,
        params: json!({"rows":rows,"guards":guards,"workspace":workspace,"sources":sources,"subjects":subjects,
            "affected":affected,"retired_faces":retired_faces,"retired_people":retired_people,"retired_looks":retired_looks,
            "moved_looks":moved_looks,"gallery_key":gallery_key(workspace),"gallery_changed":gallery_changed,
            "analysis_key":analysis_source.map(analysis_key).unwrap_or_default(),
            "expected_analysis":expected_analysis,"expected_gallery":expected_gallery,
            "checked_asset":checked_source.map(|row| &row.source.asset),"expected_item_rev":checked_source.map(|row| row.item_revision)}),
        expected,
    }))
}

fn related(fact: &Fact) -> Vec<String> {
    match fact {
        Fact::Placement { face_id, person_id, .. } => vec![
            format!("trusted.{face_id}"),
            format!("disposition.{face_id}"),
            format!("negative.{face_id}.{person_id}"),
        ],
        Fact::Disposition { face_id, .. } | Fact::Negative { face_id, .. } => vec![format!("placement.{face_id}")],
        _ => Vec::new(),
    }
}

fn check_related<'a>(fact: &Fact, active: bool, lookup: impl Fn(&str) -> Option<&'a Record>) -> Result<(), SbError> {
    let present = |key: &str| lookup(key).filter(|row| row.active).map(|row| &row.fact);
    let allowed = match fact {
        Fact::Placement { face_id, person_id, look_id, origin } => {
            let trust = present(&format!("trusted.{face_id}"));
            if trust.is_some_and(|fact| {
                !matches!(fact, Fact::Trusted { look_id: trusted, authorization: Some(auth), .. }
                if active && *origin == AssignmentOrigin::Individual && look_id.as_ref() == Some(trusted)
                    && lookup(&format!("placement.{face_id}")).is_some_and(|row| row.rev == auth.assignment_revision))
            }) {
                return Err(SbError::invalid_input("Withdraw the affected trusted exemplar in the same correction."));
            }
            !active
                || (present(&format!("negative.{face_id}.{person_id}")).is_none()
                    && !matches!(
                        present(&format!("disposition.{face_id}")),
                        Some(Fact::Disposition { disposition: Disposition::Ignore | Disposition::NotAFace, .. })
                    ))
        }
        Fact::Negative { face_id, person_id } => {
            !active
                || !matches!(present(&format!("placement.{face_id}")),
            Some(Fact::Placement { person_id: assigned, .. }) if assigned == person_id)
        }
        Fact::Disposition { face_id, disposition } => {
            !active || *disposition == Disposition::NotSure || present(&format!("placement.{face_id}")).is_none()
        }
        _ => true,
    };
    if allowed {
        Ok(())
    } else {
        Err(SbError::invalid_input("Resolve the conflicting Facial assignment and review facts together."))
    }
}

fn check_ownership<'a>(fact: &Fact, lookup: impl Fn(&str) -> Option<&'a Record>) -> Result<(), SbError> {
    let owned = |look_id: &str, person_id: &str| {
        lookup(&format!("look.{look_id}")).is_some_and(|row| {
            row.active && matches!(&row.fact, Fact::Look { person_id: owner, .. } if owner == person_id)
        })
    };
    match fact {
        Fact::Placement { person_id, look_id: Some(look_id), .. } if !owned(look_id, person_id) => {
            Err(SbError::invalid_input("Choose an active Look belonging to the selected Person."))
        }
        Fact::Trusted { face_id, look_id, authorization, .. } => {
            let reviewed = lookup(&format!("placement.{face_id}")).is_some_and(|row| {
                row.active && authorization.as_ref().is_some_and(|auth| auth.assignment_revision == row.rev)
                    && matches!(&row.fact, Fact::Placement { person_id, look_id: Some(look), origin: AssignmentOrigin::Individual, .. }
                    if look == look_id && owned(look, person_id))
            });
            if reviewed {
                Ok(())
            } else {
                Err(SbError::invalid_input("Trust requires an individually confirmed face in the same Look."))
            }
        }
        _ => Ok(()),
    }
}

const COMMIT: &str = "
LET $checked = array::concat($rows, $guards);
LET $current = $checked.map(|$r| (SELECT VALUE rev FROM ONLY type::record('sb_face_review', $r.key)) ?? 0);
LET $store = SELECT VALUE <string>store_id FROM ONLY type::record('sb_meta', 'store');
LET $assets = $sources.map(|$s| (
    (SELECT VALUE hash FROM ONLY type::record('sb_item', $s.asset) WHERE removed != true) = $s.content
    AND (SELECT VALUE file_status FROM ONLY type::record('library_item', $s.asset)) = 'available'
    AND (SELECT VALUE fetch_id FROM sb_fetched WHERE scrape_id = $s.content AND state = 'registered'
         AND how = 'stored' AND <string>item_id = <string>$s.asset LIMIT 1) != []
));
LET $people = $subjects.map(|$id| (SELECT VALUE sb_state FROM ONLY type::record('sb_subject', $id)
    WHERE kind = 'person') = 'active');
LET $face_refs = IF $retired_faces != [] {
    SELECT VALUE row_key FROM sb_face_review WHERE workspace = $workspace AND active = true
        AND face IN $retired_faces AND row_key NOT IN $affected LIMIT 1
} ELSE { [] };
LET $person_refs = IF $retired_people != [] {
    SELECT VALUE row_key FROM sb_face_review WHERE workspace = $workspace AND active = true
        AND person IN $retired_people AND row_key NOT IN $affected LIMIT 1
} ELSE { [] };
LET $changed_looks = array::concat($retired_looks, $moved_looks);
LET $look_refs = IF $changed_looks != [] {
    SELECT VALUE row_key FROM sb_face_review WHERE workspace = $workspace AND active = true
        AND look IN $changed_looks AND row_key NOT IN $affected LIMIT 1
} ELSE { [] };
LET $gallery = (SELECT VALUE rev FROM ONLY type::record('sb_face_review', $gallery_key)) ?? 0;
LET $fence = ($expected_analysis = NULL OR
        (SELECT VALUE rev FROM ONLY type::record('sb_face_analysis', $analysis_key)) = $expected_analysis)
    AND ($expected_gallery = NULL OR $gallery = $expected_gallery)
    AND ($expected_item_rev = NULL OR
        (SELECT VALUE rev FROM ONLY type::record('sb_item', $checked_asset)) = $expected_item_rev);
LET $scope = $store = <string>$workspace AND !($assets CONTAINS false) AND !($people CONTAINS false)
    AND $face_refs = [] AND $person_refs = [] AND $look_refs = [] AND $fence;
IF $scope AND $current = $checked.map(|$r| $r.expected_rev) {
    FOR $r IN $rows {
        UPSERT type::record('sb_face_review', $r.key) MERGE object::extend(
            $r.fields, { value_json: string::slice($r.fields.value_json, 1),
                         display_name: IF $r.fields.display_name != NONE { string::slice($r.fields.display_name, 1) } ELSE { NULL } }) RETURN NONE;
    };
    IF $gallery_changed {
        UPSERT type::record('sb_face_review', $gallery_key) SET rev = $gallery + 1,
            region_key = $gallery_key RETURN NONE;
    };
};
RETURN array::append($current, IF $scope { 1 } ELSE { 0 });";

fn row(
    rows: &mut Vec<(String, u64, Value)>,
    entries: &mut Vec<EntryDraft>,
    key: &str,
    rev: u64,
    value: Value,
    projection: Value,
    region_key: Option<String>,
    ctx: &SaveContext,
) {
    let mut fields = projection;
    fields["rev"] = json!(rev);
    fields["row_key"] = json!(key);
    fields["field_save"] = json!({"face_review":ctx.save_id});
    fields["region_key"] = json!(region_key.unwrap_or_else(|| format!("row.{key}")));
    fields["value_json"] = text(&value.to_string());
    rows.push((key.to_owned(), rev - 1, fields));
    let entry_key = Map::from_iter([("row_key".to_owned(), json!(key))]);
    entries.push(draft(EntryKind::FaceReview, entry_key, rev, value, ctx));
}

pub fn conflict() -> SbError {
    SbError::new(ErrorCode::RevConflict, "A Facial fact or its source changed; reload the review.")
}

fn check_id(id: &str) -> Result<(), SbError> {
    ItemId::try_from(id).map(|_| ())
}

fn check_name(name: &str) -> Result<(), SbError> {
    if name.trim().is_empty() || name.chars().count() > 160 || name.chars().any(char::is_control) {
        return Err(SbError::invalid_input("Use a nonempty Facial name of up to 160 characters."));
    }
    Ok(())
}

fn validate_trust_evidence(families: &[String], quality: f32) -> Result<(), SbError> {
    if !(0.0..=1.0).contains(&quality)
        || !(1..=16).contains(&families.len())
        || families.iter().collect::<BTreeSet<_>>().len() != families.len()
    {
        return Err(SbError::invalid_input(
            "Use finite quality and distinct verified capture families for an exemplar.",
        ));
    }
    for family in families {
        check_id(family)?;
    }
    Ok(())
}

pub fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Analysis {
    pub source: Source,
    pub scope_revision: u64,
    pub gallery_revision: u64,
    pub policy_revision: String,
    pub index_watermark: String,
    pub model_generation: String,
    #[serde(default)]
    pub coverage_complete: bool,
    #[serde(default)]
    pub held_face_ids: Vec<String>,
    pub faces: Vec<Observation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub observation_id: String,
    pub face_id: Option<String>,
    pub region: FaceRegion,
    pub quality: Option<f32>,
    pub proposal: Option<Proposal>,
    #[serde(default)]
    pub trust_evidence: Option<ObservationTrust>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub person_id: Option<String>,
    pub reason: String,
    #[serde(default)]
    pub look_id: Option<String>,
    #[serde(default)]
    pub exemplar_ids: Vec<String>,
    #[serde(default)]
    pub competitor_person_id: Option<String>,
}

impl Analysis {
    pub fn validate(&self) -> Result<(), SbError> {
        self.source.validate()?;
        check_id(&self.policy_revision)?;
        check_id(&self.index_watermark)?;
        if !is_digest(&self.model_generation)
            || self.faces.len() > MAX_ANALYSIS_FACES
            || self.held_face_ids.len() > MAX_ANALYSIS_FACES
        {
            return Err(SbError::invalid_input("Use a verified model generation and at most 100 Facial observations."));
        }
        if self.coverage_complete && !self.held_face_ids.is_empty() {
            return Err(SbError::invalid_input("Held Facial mappings require incomplete coverage."));
        }
        let mut observations = BTreeSet::new();
        let mut linked = BTreeSet::new();
        for observation in &self.faces {
            check_id(&observation.observation_id)?;
            if !observations.insert(&observation.observation_id)
                || observation.face_id.as_ref().is_some_and(|id| !linked.insert(id))
            {
                return Err(SbError::invalid_input("A Facial observation or reviewed face appears more than once."));
            }
            if let Some(face_id) = &observation.face_id {
                check_id(face_id)?;
            }
            FaceRegion::new(observation.region.bounds())?;
            if !observation.quality.is_none_or(|value| (0.0..=1.0).contains(&value)) {
                return Err(SbError::invalid_input("Use a finite Facial quality in the range from 0 to 1."));
            }
            if let Some(proposal) = &observation.proposal {
                check_id(&proposal.reason)?;
                if let Some(person_id) = &proposal.person_id {
                    check_id(person_id)?;
                }
                for id in proposal.look_id.iter().chain(&proposal.competitor_person_id).chain(&proposal.exemplar_ids) {
                    check_id(id)?;
                }
                if proposal.exemplar_ids.len() > 16
                    || (proposal.look_id.is_some() && proposal.person_id.is_none())
                    || proposal.person_id.is_some() && proposal.person_id == proposal.competitor_person_id
                {
                    return Err(SbError::invalid_input("Use bounded, distinct Facial proposal evidence."));
                }
            }
            if let Some(trust) = &observation.trust_evidence {
                validate_trust_evidence(&trust.capture_families, trust.quality)?;
            }
        }
        for id in &self.held_face_ids {
            check_id(id)?;
            if !linked.insert(id) {
                return Err(SbError::invalid_input("A Facial face cannot be both observed and held."));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalysisRow {
    pub rev: u64,
    pub analysis: Analysis,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        Source { workspace: "workspace".into(), asset: "asset".into(), content: "a".repeat(64) }
    }

    #[test]
    fn wp0390_journal_kind_round_trips_as_a_repairable_value() {
        let key = Map::from_iter([("row_key".to_owned(), json!("face.opaque_face"))]);
        let kind = EntryKind::FaceReview;
        assert_eq!(serde_json::from_value::<EntryKind>(json!("face.review")).unwrap(), kind);
        assert_eq!(voxvulgi_kernel::subject_of(kind, &key).as_deref(), Some("face.opaque_face"));
        assert_eq!(voxvulgi_kernel::value_kind_for_field(kind.field().unwrap()), Some(kind));
        assert!(SCHEMA.iter().all(|statement| voxvulgi_kernel::schema::is_additive(statement)));
    }

    #[test]
    fn wp0390_regions_and_held_mapping_are_validated() {
        assert!(FaceRegion::new([0.0, 0.0, f32::NAN, 1.0]).is_err());
        assert!(FaceRegion::new([0.4, 0.5, 0.3, 0.6]).is_err());
        assert_eq!(FaceRegion([-0.0, -0.0, 0.5, 0.5]).key(&source()), FaceRegion([0.0, 0.0, 0.5, 0.5]).key(&source()));
        let analysis = Analysis {
            source: source(),
            scope_revision: 1,
            gallery_revision: 0,
            policy_revision: "policy".into(),
            index_watermark: "incomplete".into(),
            model_generation: "b".repeat(64),
            coverage_complete: true,
            held_face_ids: vec!["held".into()],
            faces: vec![],
        };
        assert_eq!(analysis.validate().unwrap_err().code, ErrorCode::InvalidInput);
        assert!(Analysis { coverage_complete: false, ..analysis }.validate().is_ok());
    }

    #[test]
    fn wp0390_inverse_rebases_trust_only_with_its_exact_former_placement() {
        let placement = Fact::Placement {
            face_id: "face".into(),
            person_id: "person".into(),
            look_id: Some("look".into()),
            origin: AssignmentOrigin::Individual,
        };
        let trusted = Fact::Trusted {
            face_id: "face".into(),
            look_id: "look".into(),
            generation: "a".repeat(64),
            authorization: Some(TrustAuthorization {
                capture_families: vec!["family".into()],
                pose: ExemplarPose::Frontal,
                quality: 0.9,
                assignment_revision: 3,
            }),
        };
        let effects: Vec<_> = [placement, trusted]
            .into_iter()
            .map(|fact| {
                let before = Record { workspace: "workspace".into(), rev: 3, active: true, fact };
                let after = Record { rev: 4, active: false, ..before.clone() };
                Effect { key: before.fact.key(), before: Some(before), after }
            })
            .collect();
        let keys: Vec<_> = effects.iter().map(|effect| effect.key.clone()).collect();
        let current = effects.iter().map(|effect| (effect.key.clone(), effect.after.clone())).collect();
        let prior = StoredOperation {
            workspace: "workspace".into(),
            input_hash: "b".repeat(64),
            receipt: Receipt {
                operation_id: "operation".into(),
                actor: "operator".into(),
                actor_verified: true,
                applied_at_ms: 0,
                undo_of: None,
                preview_id: None,
                facts: vec![],
            },
            effects,
        };
        let revision = |change: &Change| match &change.fact {
            Fact::Trusted { authorization: Some(auth), .. } => auth.assignment_revision,
            _ => panic!("trusted fact"),
        };
        let inverse = undo_changes("workspace", &prior, &keys, &current).unwrap();
        assert_eq!(revision(&inverse[1]), 5);
        let trust_only = undo_changes("workspace", &prior, &keys[1..], &current).unwrap();
        assert_eq!(revision(&trust_only[0]), 3);
    }
}
