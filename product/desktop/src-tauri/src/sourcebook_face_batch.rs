//! Frozen Gallery manifests and independent, attributed tag and filing receipts.

use std::{collections::BTreeSet, sync::Mutex};

use cui_image_manifest::Origin;
use facial_kit::{
    review::SourceStamp,
    selection::{
        self, CompensationEligibility, FrozenSelection, ItemFence, Readback, RowResult, SelectionScope, SelectionStamp,
        VersionedId,
    },
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use voxvulgi_sourcebook_host::{
    face_review as store, facial_tag as tags, filing, read_store_rows, CommandRequest, ErrorCode, Host, SbError,
    Surface,
};

use super::{sourcebook_buckets as buckets, sourcebook_face_review::BatchReview};

const SELECTION_LIMIT: usize = 2_000;
const VIEW_LIMIT: usize = 20_000;
const PAGE_LIMIT: usize = 50;
const ATTEMPT_LIMIT: usize = 8;
const TABLE: &str = "sb_face_batch";
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

type Result<T> = std::result::Result<T, SbError>;

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Tag { tag_id: String, linked: bool },
    Filing { destination_bucket_id: String },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Target {
    Items { item_ids: Vec<String> },
    View { view: Value },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewInput {
    target: Target,
    target_person_id: String,
    action: Action,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageInput {
    preview_id: String,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UndoInput {
    preview_id: String,
    item_ids: Vec<String>,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    preview_id: String,
    manifest_revision: String,
    workspace: String,
    gallery_revision: u64,
    policy_revision: String,
    actor: String,
    actor_verified: bool,
    target_person_id: String,
    action: Action,
    total: usize,
}

#[derive(Serialize, Deserialize)]
struct Item {
    item_id: String,
    source: Option<store::SourceRow>,
    evidence_revision: String,
    state: String,
    reason: String,
    effect: Effect,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Effect {
    Tag { target: tags::Target, before: tags::LinkStamp, linked: bool },
    Filing { preview: buckets::CheckedPreview },
    Refused { reason: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Pending,
    Committed,
    Unchanged,
    Deferred,
    Stale,
    Refused,
    Failed,
    Unacknowledged,
    Undone,
}

impl State {
    fn retry(self) -> bool {
        matches!(self, Self::Pending | Self::Failed | Self::Unacknowledged)
    }

    fn reconcile_first(self) -> bool {
        matches!(self, Self::Failed | Self::Unacknowledged)
    }
}

#[derive(Serialize, Deserialize)]
struct Outcome {
    state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    operation_id: Option<String>,
}

impl Outcome {
    fn at(state: State, operation: &str, reason: Option<String>) -> Self {
        Self { state, reason, operation_id: Some(operation.into()) }
    }

    fn pending() -> Self {
        Self { state: State::Pending, reason: None, operation_id: None }
    }
}

#[derive(Deserialize)]
struct StoredItem {
    row_index: usize,
    body: String,
    result: Option<String>,
    undo_result: Option<String>,
}

#[derive(Deserialize)]
struct Count {
    result_state: State,
    count: usize,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Intent {
    preview_id: String,
    actor: String,
    actor_verified: bool,
    undo_items: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct PendingUndo {
    body: String,
    operation: String,
    undo_remaining: usize,
}

#[derive(Serialize, Deserialize)]
enum UndoPlan {
    Tag(tags::Change),
    Filing(buckets::CheckedUndoPreview),
}

struct Running(String);

impl Running {
    fn claim(preview: &str) -> Result<Self> {
        let busy = || {
            SbError::new(
                ErrorCode::Busy,
                "This Facial batch is already running. Read its status and retry the same operation.",
            )
        };
        if !RUNNING.lock().map_err(|_| busy())?.insert(preview.into()) {
            return Err(busy());
        }
        Ok(Self(preview.into()))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Ok(mut running) = RUNNING.lock() {
            running.remove(&self.0);
        }
    }
}

fn input<T: DeserializeOwned>(request: &CommandRequest) -> Result<T> {
    serde_json::from_value(request.input.clone()).map_err(|_| SbError::invalid_input("Check the Facial batch request."))
}

fn decode<T: DeserializeOwned>(data: &str) -> Result<T> {
    serde_json::from_str(data)
        .map_err(|_| SbError::new(ErrorCode::StoreRefused, "A stored Facial batch record is unreadable."))
}

fn operation(request: &CommandRequest) -> Result<String> {
    request
        .operation_id
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok())
        .map(|id| id.to_string())
        .ok_or_else(|| SbError::invalid_input("Confirm the Facial batch with an operation UUID."))
}

fn child_operation(parent: &str, item: &str, stage: &str) -> String {
    let hash = Sha256::digest(format!("sourcebook.facial.batch/{stage}/{parent}/{item}"));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes).to_string()
}

fn row_key(preview: &str, index: usize) -> String {
    format!("row.{preview}.{index:05}")
}

fn check_actor(manifest: &Manifest, request: &CommandRequest) -> Result<()> {
    if manifest.actor == request.actor && manifest.actor_verified == request.actor_verified {
        Ok(())
    } else {
        Err(SbError::new(ErrorCode::NotPermitted, "Open this Facial batch with its original actor and authorization."))
    }
}

fn unique(ids: &[String], cap: usize) -> Result<()> {
    if ids.is_empty()
        || ids.len() > cap
        || ids.iter().any(|id| id.is_empty() || id.len() > 200)
        || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
    {
        return Err(SbError::invalid_input(format!("Choose 1 to {cap} distinct Gallery items.")));
    }
    Ok(())
}

fn choose(host: &Host, target: Target, request: &CommandRequest) -> Result<Vec<String>> {
    let (ids, cap) = match target {
        Target::Items { item_ids } => (item_ids, SELECTION_LIMIT),
        Target::View { view } => {
            let (ids, over_cap) = host.facial_gallery_ids(&view, VIEW_LIMIT, &request.cancel)?;
            if over_cap {
                return Err(SbError::new(ErrorCode::TooLarge, "Narrow the Gallery view before previewing it."));
            }
            (ids, VIEW_LIMIT)
        }
    };
    unique(&ids, cap)?;
    Ok(ids)
}

fn bounded_end(total: usize, offset: usize, limit: Option<usize>) -> Result<usize> {
    let limit = limit.unwrap_or(30);
    if !(1..=PAGE_LIMIT).contains(&limit) || offset >= total {
        return Err(SbError::invalid_input("Choose an existing preview page with a limit from 1 to 50."));
    }
    Ok(offset.saturating_add(limit).min(total))
}

fn snapshot_item(
    host: &Host,
    review: &BatchReview,
    item_id: String,
    action: &Action,
    tag: Option<&tags::Target>,
) -> Result<Item> {
    let source = match store::source_row(host.port(), &item_id) {
        Ok(source) => source,
        Err(error) if error.code == ErrorCode::NotFound => {
            return Ok(Item {
                item_id,
                source: None,
                evidence_revision: "unavailable".into(),
                state: "insufficient_evidence".into(),
                reason: error.message.clone(),
                effect: Effect::Refused { reason: error.message },
            })
        }
        Err(error) => return Err(error),
    };
    let evidence = review.evidence(host, &source)?;
    let effect = match action {
        Action::Tag { linked, .. } => {
            let target = tag.ok_or_else(store::conflict)?;
            Effect::Tag { target: target.clone(), before: tags::link(host.port(), target, &item_id)?, linked: *linked }
        }
        Action::Filing { destination_bucket_id } => {
            match buckets::preview_checked(host, &item_id, Some(destination_bucket_id)) {
                Ok(preview) => Effect::Filing { preview },
                Err(error)
                    if matches!(error.code, ErrorCode::NotFound | ErrorCode::RevConflict | ErrorCode::InvalidInput) =>
                {
                    Effect::Refused { reason: error.message }
                }
                Err(error) => return Err(error),
            }
        }
    };
    Ok(Item {
        item_id,
        source: Some(source),
        evidence_revision: evidence.evidence_revision,
        state: evidence.state.into(),
        reason: evidence.reason.into(),
        effect,
    })
}

fn item_fence<'a>(item: &'a Item, workspace: &'a str) -> ItemFence<'a> {
    let (home, bucket) = match &item.effect {
        Effect::Filing { preview } => (
            Some(VersionedId { id: &preview.filing.scrape_id, revision: preview.filing.revision }),
            preview.filing.to_bucket.as_deref().zip(preview.to_bucket_revision.as_deref()).and_then(|(id, rev)| {
                u64::from_str_radix(rev.get(..16)?, 16).ok().map(|revision| VersionedId { id, revision })
            }),
        ),
        _ => (None, None),
    };
    ItemFence {
        source: SourceStamp {
            workspace_id: workspace,
            asset_id: &item.item_id,
            content_revision: item.source.as_ref().map_or("unavailable", |source| source.source.content.as_str()),
        },
        asset_revision: item.source.as_ref().map_or(0, |source| source.item_revision),
        evidence_revision: &item.evidence_revision,
        home,
        bucket,
    }
}

pub(super) fn preview(host: &Host, request: &CommandRequest) -> Result<Value> {
    let PreviewInput { target, target_person_id, action, offset, limit } = input(request)?;
    let ids = choose(host, target, request)?;
    let end = bounded_end(ids.len(), offset, limit)?;
    let review = BatchReview::read(host, &target_person_id)?;
    let tag = match &action {
        Action::Tag { tag_id, .. } => Some(tags::target(host.port(), tag_id)?),
        _ => None,
    };
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        if request.cancel.is_cancelled() {
            return Err(SbError::new(ErrorCode::Cancelled, "The Facial preview was cancelled."));
        }
        items.push(snapshot_item(host, &review, id, &action, tag.as_ref())?);
    }
    review.verify(host)?;
    let bodies: Vec<_> = items.iter().map(|item| json!(item).to_string()).collect();
    let manifest = Manifest {
        preview_id: Uuid::new_v4().to_string(),
        manifest_revision: format!(
            "{:x}",
            Sha256::digest(
                json!({
                    "action":action,"target":target_person_id,"items":bodies,"workspace":review.workspace_id(),
                    "gallery":review.gallery_revision(),"policy":review.policy_revision(),
                })
                .to_string()
            )
        ),
        workspace: review.workspace_id().into(),
        gallery_revision: review.gallery_revision(),
        policy_revision: review.policy_revision().into(),
        actor: request.actor.clone(),
        actor_verified: request.actor_verified,
        target_person_id,
        action,
        total: items.len(),
    };
    let watermark = manifest.gallery_revision.to_string();
    let frozen = FrozenSelection::new(
        SelectionStamp {
            selection_id: &manifest.preview_id,
            manifest_revision: &manifest.manifest_revision,
            total: manifest.total,
            scope: SelectionScope {
                workspace_id: &manifest.workspace,
                workspace_revision: 0,
                gallery_revision: manifest.gallery_revision,
                policy_revision: &manifest.policy_revision,
                index_watermark: &watermark,
            },
        },
        items.iter().map(|item| item_fence(item, &manifest.workspace)).collect(),
    )
    .map_err(|error| SbError::invalid_input(error.to_string()))?;
    let window = frozen.page(offset, limit.unwrap_or(30)).map_err(|error| SbError::invalid_input(error.to_string()))?;
    frozen.validate_page(window).map_err(|error| SbError::invalid_input(error.to_string()))?;
    let rows: Vec<_> = bodies.into_iter().zip(&items).enumerate().map(|(index, (body, item))| {
        json!({"key":row_key(&manifest.preview_id,index),"row_index":index,"item_id":item.item_id,"body":body})
    }).collect();
    let commit = host.port().commit(
        "CREATE type::record($table, $selection) SET body = $body RETURN NONE;
         FOR $row IN $rows { CREATE type::record($table, $row.key)
             SET selection = $selection, row_index = $row.row_index, item_id = $row.item_id, attempts = 0,
                 body = $row.body RETURN NONE; };",
        json!({"table":TABLE,"selection":manifest.preview_id,"body":json!(manifest).to_string(),"rows":rows}),
    );
    if let Err(error) = commit {
        if read_body(host, &manifest.preview_id)?.is_none() {
            return Err(error.into());
        }
    }
    response(host, &manifest, offset, end)
}

fn read_body(host: &Host, key: &str) -> Result<Option<String>> {
    read_store_rows(
        host.port(),
        "RETURN (SELECT VALUE body FROM ONLY type::record($table, $key)) ?? NULL;",
        json!({"table":TABLE,"key":key}),
    )
}

fn load(host: &Host, id: &str, request: &CommandRequest) -> Result<Manifest> {
    if Uuid::parse_str(id).is_err() {
        return Err(SbError::invalid_input("Use the ID returned by the Facial batch preview."));
    }
    let body = read_body(host, id)?
        .ok_or_else(|| SbError::new(ErrorCode::NotFound, "This Facial batch preview is unavailable."))?;
    let manifest: Manifest = decode(&body)?;
    check_actor(&manifest, request)?;
    if manifest.workspace != store::workspace(host.port())? {
        return Err(store::conflict());
    }
    Ok(manifest)
}

fn read_rows(host: &Host, manifest: &Manifest, offset: usize, end: usize) -> Result<Vec<StoredItem>> {
    let keys: Vec<_> = (offset..end).map(|index| row_key(&manifest.preview_id, index)).collect();
    let rows: Vec<StoredItem> = read_store_rows(
        host.port(),
        "SELECT row_index, body, result, undo_result FROM $keys.map(|$key| type::record($table,$key))
            WHERE selection = $selection ORDER BY row_index;",
        json!({"table":TABLE,"selection":manifest.preview_id,"keys":keys}),
    )?;
    if rows.len() != end - offset || rows.iter().enumerate().any(|(i, row)| row.row_index != offset + i) {
        return Err(SbError::new(ErrorCode::StoreRefused, "The frozen Facial batch selection is incomplete."));
    }
    Ok(rows)
}

fn applied_operation(host: &Host, manifest: &Manifest) -> Result<Option<String>> {
    read_store_rows(
        host.port(),
        "RETURN (SELECT VALUE operation FROM ONLY type::record($table, $key)) ?? NULL;",
        json!({"table":TABLE,"key":manifest.preview_id}),
    )
}

fn response(host: &Host, manifest: &Manifest, offset: usize, end: usize) -> Result<Value> {
    let counts: Vec<Count> = read_store_rows(
        host.port(),
        "SELECT result_state, count() AS count FROM sb_face_batch WHERE selection = $selection
            AND result_state != NONE GROUP BY result_state;",
        json!({"selection":manifest.preview_id}),
    )?;
    let mut progress = json!({"pending":manifest.total,"committed":0,"unchanged":0,"deferred":0,
        "stale":0,"refused":0,"failed":0,"unacknowledged":0,"undone":0});
    let mut pending = manifest.total;
    let mut resumable = 0;
    for Count { result_state, count } in counts {
        let key = json!(result_state);
        progress[key.as_str().ok_or_else(store::conflict)?] = json!(count);
        pending = pending.checked_sub(count).ok_or_else(store::conflict)?;
        if result_state.retry() {
            resumable += count;
        }
    }
    progress["pending"] = json!(pending);
    progress["resumable"] = json!(resumable + pending);
    let mut items = Vec::with_capacity(end - offset);
    for row in read_rows(host, manifest, offset, end)? {
        let item: Item = decode(&row.body)?;
        let result = row.result.map(|body| decode(&body)).transpose()?.unwrap_or_else(Outcome::pending);
        let undo_result = row.undo_result.map(|body| decode::<Outcome>(&body)).transpose()?;
        items.push(json!({"item_id":item.item_id,"state":item.state,"reason":item.reason,
            "effect":item.effect,"result":result,"undo":undo_result}));
    }
    let open_undo: Option<PendingUndo> = read_store_rows(
        host.port(),
        "RETURN (SELECT body, operation, undo_remaining FROM ONLY
            type::record($table,type::record($table,$key).last_undo ?? '-') WHERE undo_remaining > 0) ?? NULL;",
        json!({"table":TABLE,"key":manifest.preview_id}),
    )?;
    let undo_resume = open_undo
        .map(|open| -> Result<_> {
            let intent: Intent = decode(&open.body)?;
            Ok(json!({"operation_id":open.operation,"item_ids":intent.undo_items,"remaining":open.undo_remaining}))
        })
        .transpose()?;
    Ok(json!({
        "preview_id":manifest.preview_id,"manifest_revision":manifest.manifest_revision,"action":manifest.action,"target_person_id":manifest.target_person_id,
        "total":manifest.total,"offset":offset,"next_offset":(end < manifest.total).then_some(end),
        "operation_id":applied_operation(host,manifest)?,"progress":progress,"items":items,"undo_resume":undo_resume,
    }))
}

pub(super) fn page(host: &Host, request: &CommandRequest) -> Result<Value> {
    let page: PageInput = input(request)?;
    let manifest = load(host, &page.preview_id, request)?;
    response(host, &manifest, page.offset, bounded_end(manifest.total, page.offset, page.limit)?)
}

pub(super) fn status(host: &Host, request: &CommandRequest) -> Result<Value> {
    page(host, request)
}

fn bind(host: &Host, manifest: &Manifest, op: &str, undo_items: Option<Vec<String>>) -> Result<()> {
    let intent = Intent {
        preview_id: manifest.preview_id.clone(),
        actor: manifest.actor.clone(),
        actor_verified: manifest.actor_verified,
        undo_items,
    };
    let key = format!("operation.{op}");
    let reused =
        || SbError::new(ErrorCode::OperationReused, "This operation ID belongs to another Facial batch action.");
    if let Some(prior) = read_body(host, &key)? {
        return if decode::<Intent>(&prior)? == intent { Ok(()) } else { Err(reused()) };
    }
    let commit = host.port().commit(
        "LET $manifest = type::record($table,$selection);
         LET $previous_undo = type::record($table,$manifest.last_undo ?? '-');
         IF ($undo AND ($previous_undo.undo_remaining ?? 0) = 0) OR (!$undo AND $manifest.operation = NONE) {
            CREATE type::record($table,$key) SET body = $body, operation = $operation,
                undo_remaining = $undo_remaining RETURN NONE;
            IF $undo { UPDATE $manifest SET last_undo = $key RETURN NONE; }
            ELSE { UPDATE $manifest SET operation = $operation RETURN NONE; };
         };",
        json!({"table":TABLE,"selection":manifest.preview_id,"key":key,"body":json!(intent).to_string(),
            "operation":op,"undo":intent.undo_items.is_some(),"undo_remaining":intent.undo_items.as_ref().map(Vec::len)}),
    );
    if let Some(prior) = read_body(host, &key)? {
        return if decode::<Intent>(&prior)? == intent { Ok(()) } else { Err(reused()) };
    }
    commit?;
    if intent.undo_items.is_some() {
        return Err(SbError::new(ErrorCode::Busy, "Resume this batch’s pending undo before starting another."));
    }
    Err(store::conflict())
}

fn write_outcome(host: &Host, manifest: &Manifest, row: usize, result: &Outcome, attempted: bool) -> Result<()> {
    host.port().commit(
        "UPDATE type::record($table,$key) SET result = $result, result_state = $state,
            attempts += $inc WHERE selection = $selection RETURN NONE;",
        json!({"table":TABLE,"key":row_key(&manifest.preview_id,row),"selection":manifest.preview_id,
            "result":json!(result).to_string(),"state":result.state,"inc":u8::from(attempted)}),
    )?;
    Ok(())
}

fn cas_scope(host: &Host, manifest: &Manifest, review: &Result<BatchReview>, item: &Item) -> Result<store::SourceRow> {
    let review = review.as_ref().map_err(|error| {
        if matches!(error.code, ErrorCode::InvalidInput | ErrorCode::NotFound) {
            store::conflict()
        } else {
            error.clone()
        }
    })?;
    if review.workspace_id() != manifest.workspace
        || review.gallery_revision() != manifest.gallery_revision
        || review.policy_revision() != manifest.policy_revision
    {
        return Err(store::conflict());
    }
    let current = store::source_row(host.port(), &item.item_id)?;
    if Some(&current) != item.source.as_ref()
        || review.evidence(host, &current)?.evidence_revision != item.evidence_revision
    {
        return Err(store::conflict());
    }
    review.verify(host)?;
    Ok(current)
}

fn origin(request: &CommandRequest) -> Origin {
    match request.surface {
        Surface::Window => Origin::Gui,
        Surface::Bridge => Origin::Headless,
    }
}

fn tag_outcome(receipt: &tags::Receipt, undo: bool) -> Outcome {
    let state = if receipt.before == receipt.after {
        State::Unchanged
    } else if undo {
        State::Undone
    } else {
        State::Committed
    };
    Outcome::at(state, &receipt.operation_id, None)
}

fn filing_outcome(receipt: &filing::MoveReceipt, undo: bool) -> Outcome {
    let (state, reason) = match receipt.state {
        filing::MoveState::Conflict => (State::Stale, Some("Filing stopped at a revision or physical-home conflict.")),
        filing::MoveState::Pending => (State::Unacknowledged, Some("The filing intent is pending verified readback.")),
        _ if !receipt.sorter_confirmed => {
            (State::Unacknowledged, Some("The Sorter has not acknowledged the committed home."))
        }
        filing::MoveState::Committed if receipt.readback == Some(filing::MoveReadback::Superseded) => (
            if undo { State::Undone } else { State::Committed },
            Some("A later filing changed the home after this commit."),
        ),
        _ if receipt.readback != Some(filing::MoveReadback::VerifiedAfter) => {
            (State::Stale, Some("The filed original no longer matches its committed home."))
        }
        filing::MoveState::Unchanged => (State::Unchanged, None),
        filing::MoveState::Committed if undo => (State::Undone, None),
        filing::MoveState::Committed => (State::Committed, None),
    };
    Outcome::at(state, &receipt.operation_id, reason.map(str::to_owned))
}

fn error_outcome(error: SbError, operation: &str) -> Outcome {
    let state = match error.code {
        ErrorCode::RevConflict | ErrorCode::NotFound | ErrorCode::OperationReused => State::Stale,
        ErrorCode::InvalidInput | ErrorCode::NotPermitted | ErrorCode::TooLarge => State::Refused,
        ErrorCode::StoreSlow | ErrorCode::StoreUnavailable | ErrorCode::StoreRefused => State::Unacknowledged,
        _ => State::Failed,
    };
    Outcome::at(state, operation, Some(error.message))
}

fn apply_row(
    host: &Host,
    request: &CommandRequest,
    manifest: &Manifest,
    review: &Result<BatchReview>,
    item: &Item,
    op: &str,
    retry: bool,
) -> Result<Outcome> {
    let actor = &request.actor;
    match &item.effect {
        Effect::Refused { reason } => Ok(Outcome::at(State::Refused, op, Some(reason.clone()))),
        Effect::Tag { target, before, linked } => {
            if retry {
                if let Some(receipt) = tags::read_receipt(host.port(), op, actor)? {
                    if receipt.item_id != item.item_id
                        || receipt.target != *target
                        || receipt.before != *before
                        || receipt.after.linked != *linked
                        || receipt.actor_verified != request.actor_verified
                    {
                        return Err(store::conflict());
                    }
                    return Ok(tag_outcome(&receipt, false));
                }
            }
            let source = cas_scope(host, manifest, review, item)?;
            let change = tags::Change {
                source,
                target: target.clone(),
                gallery_revision: manifest.gallery_revision,
                before: before.clone(),
                linked: *linked,
            };
            host.save_facial_tag(&change, op, actor, request.actor_verified, &request.cancel)
                .map(|receipt| tag_outcome(&receipt, false))
        }
        Effect::Filing { preview } => {
            let prior = if retry { buckets::status_checked(host, op, actor)? } else { None };
            if let Some(receipt) = &prior {
                if receipt.item_id != item.item_id
                    || receipt.scrape_id != preview.filing.scrape_id
                    || receipt.to_bucket != preview.filing.to_bucket
                    || receipt.undo_of.is_some()
                {
                    return Err(store::conflict());
                }
                let result = filing_outcome(receipt, false);
                if !result.state.retry() {
                    return Ok(result);
                }
            } else {
                cas_scope(host, manifest, review, item)?;
            }
            buckets::apply_checked(host, preview, op, actor, origin(request))
                .map(|receipt| filing_outcome(&receipt, false))
        }
    }
}

pub(super) fn confirm(host: &Host, request: &CommandRequest) -> Result<Value> {
    let page: PageInput = input(request)?;
    let manifest = load(host, &page.preview_id, request)?;
    let end = bounded_end(manifest.total, page.offset, page.limit)?;
    let _run = Running::claim(&manifest.preview_id)?;
    let op = operation(request)?;
    bind(host, &manifest, &op, None)?;
    let review = BatchReview::read(host, &manifest.target_person_id);
    let next: Vec<StoredItem> = read_store_rows(
        host.port(),
        "SELECT row_index, body, result, attempts FROM sb_face_batch WHERE selection = $selection AND row_index != NONE
            AND (result_state = NONE OR result_state IN ['failed','unacknowledged'])
            ORDER BY attempts, row_index LIMIT $limit;",
        json!({"selection":manifest.preview_id,"limit":ATTEMPT_LIMIT}),
    )?;
    for row in next {
        if request.cancel.is_cancelled() {
            break;
        }
        let item: Item = decode(&row.body)?;
        let child = child_operation(&op, &item.item_id, "apply");
        let retry = row
            .result
            .map(|body| decode::<Outcome>(&body))
            .transpose()?
            .is_some_and(|prior| prior.state.reconcile_first());
        write_outcome(host, &manifest, row.row_index, &Outcome::at(State::Unacknowledged, &child, None), true)?;
        let result = apply_row(host, request, &manifest, &review, &item, &child, retry)
            .unwrap_or_else(|error| error_outcome(error, &child));
        write_outcome(host, &manifest, row.row_index, &result, false)?;
    }
    response(host, &manifest, page.offset, end)
}

fn plan_undo(host: &Host, item: &Item, request: &CommandRequest, prior: &str) -> Result<UndoPlan> {
    match &item.effect {
        Effect::Tag { target, .. } => {
            let receipt = tags::read_receipt(host.port(), prior, &request.actor)?.ok_or_else(store::conflict)?;
            if receipt.item_id != item.item_id
                || receipt.actor_verified != request.actor_verified
                || receipt.target != *target
                || receipt.before == receipt.after
            {
                return Err(store::conflict());
            }
            let source = store::source_row(host.port(), &item.item_id)?;
            if Some(&source.source) != item.source.as_ref().map(|original| &original.source) {
                return Err(store::conflict());
            }
            let current = tags::link(host.port(), target, &item.item_id)?;
            if selection::compensation_eligibility(RowResult::Committed, &receipt.after, Readback::Observed(&current))
                != CompensationEligibility::Eligible
            {
                return Err(store::conflict());
            }
            Ok(UndoPlan::Tag(tags::Change {
                gallery_revision: store::gallery_revision(host.port(), &source.source.workspace)?,
                source,
                target: tags::target(host.port(), &target.tag_id)?,
                before: receipt.after,
                linked: receipt.before.linked,
            }))
        }
        Effect::Filing { .. } => buckets::preview_undo_checked(host, prior, &request.actor).map(UndoPlan::Filing),
        Effect::Refused { .. } => Err(store::conflict()),
    }
}

fn run_undo(host: &Host, request: &CommandRequest, plan: &UndoPlan, child: &str) -> Result<Outcome> {
    match plan {
        UndoPlan::Tag(change) => host
            .save_facial_tag(change, child, &request.actor, request.actor_verified, &request.cancel)
            .map(|receipt| tag_outcome(&receipt, true)),
        UndoPlan::Filing(preview) => buckets::undo_checked(host, preview, child, &request.actor, origin(request))
            .map(|receipt| filing_outcome(&receipt, true)),
    }
}

fn write_undo(
    host: &Host,
    manifest: &Manifest,
    row: usize,
    result: &Outcome,
    child: &str,
    plan: Option<&UndoPlan>,
) -> Result<()> {
    host.port().commit(
        "LET $item = type::record($table,$key);
         IF $item.undo_operation = NONE OR $item.undo_operation = $child {
            IF $plan != NULL { UPSERT type::record($table,$plan_key) SET body = $plan RETURN NONE; };
            UPDATE $item SET undo_operation = $child, undo_result = $result,
                result_state = IF $undone { 'undone' } ELSE { $item.result_state } RETURN NONE;
         };",
        json!({"table":TABLE,"key":row_key(&manifest.preview_id,row),"child":child,"result":json!(result).to_string(),
            "undone":result.state == State::Undone,"plan_key":format!("undo.{child}"),"plan":plan.map(|value| json!(value).to_string())}),
    )?;
    let owner: Option<String> = read_store_rows(
        host.port(),
        "RETURN (SELECT VALUE undo_operation FROM ONLY type::record($table,$key)) ?? NULL;",
        json!({"table":TABLE,"key":row_key(&manifest.preview_id,row)}),
    )?;
    if owner.as_deref() != Some(child) {
        return Err(store::conflict());
    }
    Ok(())
}

pub(super) fn undo(host: &Host, request: &CommandRequest) -> Result<Value> {
    let input: UndoInput = input(request)?;
    let manifest = load(host, &input.preview_id, request)?;
    let end = bounded_end(manifest.total, input.offset, input.limit)?;
    unique(&input.item_ids, SELECTION_LIMIT)?;
    let _run = Running::claim(&manifest.preview_id)?;
    let op = operation(request)?;
    let apply = applied_operation(host, &manifest)?.ok_or_else(store::conflict)?;
    let mut rows: Vec<StoredItem> = read_store_rows(
        host.port(),
        "SELECT row_index, body, result, undo_result FROM sb_face_batch
            WHERE selection = $selection AND item_id IN $ids ORDER BY row_index;",
        json!({"selection":manifest.preview_id,"ids":input.item_ids}),
    )?;
    if rows.len() != input.item_ids.len() {
        return Err(store::conflict());
    }
    for row in &rows {
        let applied = row.result.as_deref().map(decode::<Outcome>).transpose()?;
        if !applied.is_some_and(|result| result.state == State::Committed) {
            return Err(SbError::invalid_input("Select only rows with a committed batch effect to undo."));
        }
    }
    rows.sort_by_key(|row| row.undo_result.is_some());
    bind(host, &manifest, &op, Some(input.item_ids))?;
    let mut remaining = 0;
    let mut attempted = 0;
    for row in rows {
        let item: Item = decode(&row.body)?;
        let child = child_operation(&op, &item.item_id, "undo");
        let existing = row.undo_result.as_deref().map(decode::<Outcome>).transpose()?;
        if existing
            .as_ref()
            .is_some_and(|prior| prior.operation_id.as_deref() != Some(child.as_str()) || !prior.state.retry())
        {
            continue;
        }
        if request.cancel.is_cancelled() || attempted == ATTEMPT_LIMIT {
            remaining += 1;
            continue;
        }
        attempted += 1;
        let prior = child_operation(&apply, &item.item_id, "apply");
        let plan = match read_body(host, &format!("undo.{child}"))? {
            Some(body) => decode(&body),
            None => plan_undo(host, &item, request, &prior),
        };
        let outcome = match plan {
            Err(error) => error_outcome(error, &child),
            Ok(plan) => {
                write_undo(
                    host,
                    &manifest,
                    row.row_index,
                    &Outcome::at(State::Unacknowledged, &child, None),
                    &child,
                    Some(&plan),
                )?;
                run_undo(host, request, &plan, &child).unwrap_or_else(|error| error_outcome(error, &child))
            }
        };
        write_undo(host, &manifest, row.row_index, &outcome, &child, None)?;
        if outcome.state.retry() {
            remaining += 1;
        }
    }
    host.port().commit(
        "UPDATE type::record($table,$key) SET undo_remaining = $remaining RETURN NONE;",
        json!({"table":TABLE,"key":format!("operation.{op}"),"remaining":remaining}),
    )?;
    let mut result = response(host, &manifest, input.offset, end)?;
    result["undo_resumable"] = json!(remaining);
    result["undo_operation_id"] = json!(op);
    Ok(result)
}
