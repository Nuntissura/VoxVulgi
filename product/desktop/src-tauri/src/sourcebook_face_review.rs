//! Sourcebook's Facial review commands. Facts and receipts stay with Sourcebook.

use serde::Deserialize;
use serde_json::{json, Value};
use voxvulgi_sourcebook_host::{face_review as store, CommandRequest, Host, SbError, Surface};
use super::{sourcebook_face_batch as batch, sourcebook_stills as stills};

#[path = "sourcebook_face_actions.rs"]
mod actions;
#[path = "sourcebook_face_analysis.rs"]
mod analysis;
#[path = "sourcebook_face_groups.rs"]
mod groups;
#[path = "sourcebook_face_views.rs"]
mod views;
pub(super) use self::analysis::{acquire as acquire_analysis, prepare as prepare_analysis, GalleryCache};
pub(super) use self::views::BatchReview;

pub(super) const GET: &str = "sourcebook.facial.review.get";
pub(super) const ANALYZE: &str = "sourcebook.facial.review.analyze";
pub(super) const PREVIEW: &str = "sourcebook.facial.review.preview";
pub(super) const APPLY: &str = "sourcebook.facial.review.apply";
pub(super) const GROUPS: &str = "sourcebook.facial.review.groups";
const BATCH_PREVIEW: &str = "sourcebook.facial.batch.preview";
const BATCH_PAGE: &str = "sourcebook.facial.batch.page";
const BATCH_STATUS: &str = "sourcebook.facial.batch.status";
const BATCH_CONFIRM: &str = "sourcebook.facial.batch.confirm";
const BATCH_UNDO: &str = "sourcebook.facial.batch.undo";

pub(super) fn serves(command: &str) -> bool {
    stills::serves(command) || matches!(command, GET | ANALYZE | PREVIEW | APPLY | GROUPS
        | BATCH_PREVIEW | BATCH_PAGE | BATCH_STATUS | BATCH_CONFIRM | BATCH_UNDO)
}

pub(super) fn mutates(command: &str) -> bool {
    matches!(command, ANALYZE | APPLY | BATCH_PREVIEW | BATCH_CONFIRM | BATCH_UNDO | stills::START | stills::CONTROL)
}

pub(super) fn descriptors(actions_enabled: bool) -> impl Iterator<Item = Value> {
    [
        (GET, "Read Sourcebook face review and identity evidence."),
        (
            ANALYZE,
            "Analyze a current registered image with the configured model profile.",
        ),
        (
            PREVIEW,
            "Preview the exact facts affected by a face review action.",
        ),
        (
            APPLY,
            "Apply a current face review preview and return an attributed receipt.",
        ),
        (
            GROUPS,
            "Review unnamed group proposals in a bounded image selection.",
        ),
        (BATCH_PREVIEW, "Freeze Sourcebook image selection and preview exact tag or filing effects."),
        (BATCH_PAGE, "Read a page of the original frozen selection."),
        (BATCH_STATUS, "Read per-image batch results and recovery status."),
        (BATCH_CONFIRM, "Apply a previously previewed batch to its exact selection."),
        (BATCH_UNDO, "Undo explicitly selected current batch effects."),
    ]
    .into_iter()
    .filter(move |(name, _)| actions_enabled || !mutates(name))
    .map(|(name, summary)| {
        let effect = if mutates(name) { "write" } else { "read" };
        json!({"name": name, "effect": effect, "summary": summary})
    })
    .chain(stills::descriptors(actions_enabled))
}

pub(super) fn dispatch(host: &Host, request: &CommandRequest) -> Result<Value, SbError> {
    if matches!(request.surface, Surface::Bridge) && request.actor_verified {
        return Err(SbError::new(
            voxvulgi_sourcebook_host::ErrorCode::NotPermitted,
            "Use the full bridge token or the Sourcebook window to review faces.",
        ));
    }
    let _operation = host.enter_command()?;
    match request.command.as_str() {
        GET => views::get(host, &request.input, &request.actor),
        ANALYZE => {
            let input: AnalyzeRequest = parse(&request.input)?;
            analysis::analyze(host, &input.item_id, input.expected_item_revision)?;
            views::item(host, &input.item_id, &request.actor)
        }
        PREVIEW => actions::preview(host, request),
        APPLY => actions::apply(host, request),
        GROUPS => groups::review(host, &request.input),
        BATCH_PREVIEW => batch::preview(host, request),
        BATCH_PAGE => batch::page(host, request),
        BATCH_STATUS => batch::status(host, request),
        BATCH_CONFIRM => batch::confirm(host, request),
        BATCH_UNDO => batch::undo(host, request),
        command if stills::serves(command) => stills::dispatch(host, request),
        _ => Err(SbError::invalid_input(
            "Choose an existing face review command.",
        )),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnalyzeRequest {
    item_id: String,
    expected_item_revision: u64,
}

fn parse<T: serde::de::DeserializeOwned>(input: &Value) -> Result<T, SbError> {
    serde_json::from_value(input.clone())
        .map_err(|_| SbError::invalid_input("Check the Sourcebook face review request."))
}
