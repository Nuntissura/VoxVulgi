//! Exact plans for checked filing with the existing Sourcebook Sorter session.

use cui_image_manifest::Origin;
use cui_sort_core::{slugify, BatchConfig, Session, BATCH_SCHEMA, CONFIG_FILE, UNSORTED};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};
use voxvulgi_sourcebook_host::{filing, ErrorCode, Host, SbError};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct CheckedPreview {
    pub filing: filing::FilingPreview,
    pub from_bucket_revision: Option<String>,
    pub to_bucket_revision: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct CheckedUndoPreview {
    pub filing: filing::UndoPreview,
    pub from_bucket_revision: Option<String>,
    pub to_bucket_revision: Option<String>,
}

fn conflict() -> SbError {
    SbError::new(
        ErrorCode::RevConflict,
        "The image, bucket or affected book links changed. Refresh the filing preview.",
    )
}

fn sorter_error(_: impl std::fmt::Display) -> SbError {
    SbError::new(ErrorCode::StoreRefused, "Sourcebook could not read or update the Sorter decision. Check filing status before retrying.")
}

struct BucketRevision {
    subject_id: Option<String>,
    revision: String,
}

struct BucketConfig {
    config: BatchConfig,
    links: Value,
    changed_at: u128,
}

impl BucketConfig {
    fn read(dir: &Path) -> Result<Self, SbError> {
        let path = dir
            .join(slugify("gallery").map_err(sorter_error)?)
            .join(CONFIG_FILE);
        let revision = |path: &Path| -> Result<u128, SbError> {
            Ok(fs::metadata(path)
                .and_then(|metadata| metadata.modified())
                .map_err(sorter_error)?
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(sorter_error)?
                .as_nanos())
        };
        let changed_at = revision(&path)?;
        let config: BatchConfig = read_config(&path).map_err(sorter_error)?;
        let links = read_config(&dir.join("links.json")).map_err(sorter_error)?;
        if config.schema != BATCH_SCHEMA || revision(&path)? != changed_at {
            return Err(conflict());
        }
        Ok(Self {
            config,
            links,
            changed_at,
        })
    }

    fn bucket(&self, id: Option<&str>) -> Result<Option<BucketRevision>, SbError> {
        let Some(id) = id else {
            return Ok(None);
        };
        let bucket = self
            .config
            .buckets
            .iter()
            .find(|bucket| bucket.id == id && !bucket.builtin)
            .ok_or_else(conflict)?;
        let link = &self.links["links"][id];
        if !link.is_object() {
            return Err(conflict());
        }
        let state = json!([
            self.config.batch_id,
            self.config.source_root_id,
            self.changed_at.to_string(),
            bucket,
            link
        ]);
        let revision = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&state).map_err(sorter_error)?)
        );
        Ok(Some(BucketRevision {
            subject_id: link["subject_id"].as_str().map(str::to_owned),
            revision,
        }))
    }
}

fn read_config<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn bucket_pair(
    dir: &Path,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<(Option<BucketRevision>, Option<BucketRevision>), SbError> {
    if from.is_none() && to.is_none() {
        return Ok((None, None));
    }
    let config = BucketConfig::read(dir)?;
    Ok((config.bucket(from)?, config.bucket(to)?))
}

pub(crate) fn preview_checked(
    host: &Host,
    item_id: &str,
    bucket: Option<&str>,
) -> Result<CheckedPreview, SbError> {
    let home = filing::preview_move(host.port(), item_id, None, None, None)?;
    let (_, dir, _) = host.sorter_paths();
    let (from, to) = bucket_pair(&dir, home.from_bucket.as_deref(), bucket)?;
    let target = to.as_ref().and_then(|row| row.subject_id.as_deref());
    let former = target.and_then(|_| from.as_ref()?.subject_id.as_deref());
    for subject in target.into_iter().chain(former) {
        host.check_bucket_subject(subject)?;
    }
    let filing = filing::preview_move(host.port(), item_id, bucket, target, former)?;
    if filing.from_bucket != home.from_bucket
        || filing.revision != home.revision
        || filing.scrape_id != home.scrape_id
    {
        return Err(conflict());
    }
    Ok(CheckedPreview {
        filing,
        from_bucket_revision: from.map(|row| row.revision),
        to_bucket_revision: to.map(|row| row.revision),
    })
}

pub(crate) fn status_checked(
    host: &Host,
    operation_id: &str,
    actor: &str,
) -> Result<Option<filing::MoveReceipt>, SbError> {
    let (root, _, _) = host.sorter_paths();
    filing::move_readback(host.port(), &root, operation_id, actor)
}

pub(crate) fn preview_undo_checked(
    host: &Host,
    operation_id: &str,
    actor: &str,
) -> Result<CheckedUndoPreview, SbError> {
    let status = status_checked(host, operation_id, actor)?.ok_or_else(conflict)?;
    if !status.sorter_confirmed || status.readback != Some(filing::MoveReadback::VerifiedAfter) {
        return Err(conflict());
    }
    let filing = filing::preview_undo(host.port(), operation_id, actor)?;
    let plan = &filing.move_preview;
    let (_, dir, _) = host.sorter_paths();
    let (from, to) = bucket_pair(&dir, plan.from_bucket.as_deref(), plan.to_bucket.as_deref())?;
    Ok(CheckedUndoPreview {
        filing,
        from_bucket_revision: from.map(|row| row.revision),
        to_bucket_revision: to.map(|row| row.revision),
    })
}

pub(crate) fn apply_checked(
    host: &Host,
    preview: &CheckedPreview,
    operation_id: &str,
    actor: &str,
    origin: Origin,
) -> Result<filing::MoveReceipt, SbError> {
    apply(host, preview, operation_id, actor, origin, None)
}

pub(crate) fn undo_checked(
    host: &Host,
    preview: &CheckedUndoPreview,
    operation_id: &str,
    actor: &str,
    origin: Origin,
) -> Result<filing::MoveReceipt, SbError> {
    let plan = CheckedPreview {
        filing: preview.filing.move_preview.clone(),
        from_bucket_revision: preview.from_bucket_revision.clone(),
        to_bucket_revision: preview.to_bucket_revision.clone(),
    };
    apply(
        host,
        &plan,
        operation_id,
        actor,
        origin,
        Some(&preview.filing.original.operation_id),
    )
}

fn apply(
    host: &Host,
    preview: &CheckedPreview,
    operation_id: &str,
    actor: &str,
    origin: Origin,
    undo_of: Option<&str>,
) -> Result<filing::MoveReceipt, SbError> {
    if !host.fetch_saves_ready() {
        return Err(SbError::new(
            ErrorCode::NotReady,
            "Check Sourcebook save status before filing.",
        ));
    }
    let (_, dir, _) = host.sorter_paths();
    let _guard = super::filing_guard(&dir).map_err(sorter_error)?;
    let (root, _, _) = host.sorter_paths();
    let plan = &preview.filing;
    let previous = filing::move_status(host.port(), operation_id, actor)?;
    if !previous
        .as_ref()
        .is_some_and(|receipt| receipt.sorter_confirmed)
    {
        let (from, to) = bucket_pair(&dir, plan.from_bucket.as_deref(), plan.to_bucket.as_deref())?;
        if from.map(|row| row.revision) != preview.from_bucket_revision
            || to.map(|row| row.revision) != preview.to_bucket_revision
        {
            return Err(conflict());
        }
    }
    let request = json!({
        "operation_id": operation_id, "actor": actor, "actor_verified": origin == Origin::Gui,
        "item_id": plan.item_id, "revision": plan.revision,
        "bucket_id": plan.to_bucket, "subject_id": plan.subject_id, "old_subject_id": plan.old_subject_id,
        "undo": undo_of.is_some(), "undo_of": undo_of, "checked": plan,
    });
    filing::move_item(host.port(), &root, &request)?;
    let receipt = status_checked(host, operation_id, actor)?.ok_or_else(conflict)?;
    if receipt.sorter_confirmed || receipt.state == filing::MoveState::Conflict {
        return Ok(receipt);
    }
    if receipt.readback != Some(filing::MoveReadback::VerifiedAfter) {
        return Err(conflict());
    }
    let mut sorter = Session::open_with_buckets(&root, &dir, "gallery", true, Some(vec![]))
        .map_err(sorter_error)?;
    if !sorter
        .index()
        .entries
        .iter()
        .any(|entry| entry.key == receipt.scrape_id && !entry.missing)
    {
        let keys = filing::owned(host.port())?
            .into_iter()
            .map(|row| {
                row["scrape_id"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(conflict)
            })
            .collect::<Result<Vec<_>, _>>()?;
        sorter.sync_decision_keys(&keys).map_err(sorter_error)?;
    }
    sorter
        .assign(
            std::slice::from_ref(&receipt.scrape_id),
            receipt.to_bucket.as_deref().unwrap_or(UNSORTED),
            Some(format!("Sourcebook filing {operation_id}")),
            origin,
            actor,
        )
        .map_err(sorter_error)?;
    filing::confirm_sorter(host.port(), &receipt)?;
    status_checked(host, operation_id, actor)?.ok_or_else(conflict)
}
