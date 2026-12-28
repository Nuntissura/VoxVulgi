//! Read-only plans and durable, scoped receipts for explicitly confirmed filing.

use super::{conflict, key, Request};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use voxvulgi_kernel::{store_ext::read_last, SbError, StorePort};
use voxvulgi_subjects::rows::book_key;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BookLink {
    pub subject_id: String,
    pub revision: Option<u64>,
    pub in_book: bool,
    pub hidden: bool,
    pub added: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkAction {
    Hide,
    AddOrReveal,
    Unchanged,
    Restore,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinkPreview {
    pub current: BookLink,
    pub action: LinkAction,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FilingPreview {
    pub item_id: String,
    pub scrape_id: String,
    pub revision: u64,
    pub from_bucket: Option<String>,
    pub to_bucket: Option<String>,
    pub subject_id: Option<String>,
    pub old_subject_id: Option<String>,
    pub links: Vec<LinkPreview>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinkChange {
    pub before: BookLink,
    pub after: BookLink,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveState {
    Pending,
    Committed,
    Unchanged,
    Conflict,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveReadback {
    VerifiedBefore,
    VerifiedAfter,
    Superseded,
    Conflict,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MoveReceipt {
    pub operation_id: String,
    pub actor: String,
    #[serde(default)]
    pub actor_verified: bool,
    pub state: MoveState,
    pub item_id: String,
    pub scrape_id: String,
    pub from_bucket: Option<String>,
    pub to_bucket: Option<String>,
    pub before_revision: u64,
    pub after_revision: Option<u64>,
    pub links: Vec<LinkChange>,
    pub undo_of: Option<String>,
    #[serde(default)]
    pub readback: Option<MoveReadback>,
    #[serde(default)]
    pub sorter_confirmed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UndoPreview {
    pub original: MoveReceipt,
    pub move_preview: FilingPreview,
}

#[derive(Deserialize)]
struct Source {
    scrape_id: String,
    revision: u64,
    bucket_id: Option<String>,
    store_path: String,
    media_path: String,
}

#[derive(Deserialize)]
struct StoredLink {
    revision: u64,
    in_book: bool,
    hidden: bool,
    added: bool,
}

pub(super) fn valid_bucket(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

const READ_SOURCE: &str = r"
LET $hash = SELECT VALUE hash FROM ONLY type::record('sb_item', $item) WHERE removed != true;
LET $home = type::record('sb_home', $hash ?? '-');
LET $owned = SELECT store_path FROM sb_fetched WHERE scrape_id = $hash AND state = 'registered'
    AND how = 'stored' AND <string>item_id = <string>$item LIMIT 1;
LET $lib = SELECT file_status, media_path FROM ONLY type::record('library_item', $item);
RETURN IF $hash != NONE AND $owned != [] AND $lib != NONE AND ($lib.file_status ?? 'available') = 'available' {
    { scrape_id: $hash, revision: ($home.revision ?? 0), bucket_id: ($home.bucket_id ?? NULL),
      store_path: $owned[0].store_path, media_path: $lib.media_path }
} ELSE { NULL };
";

const READ_LINK: &str = r"
RETURN (SELECT (rev ?? 0) as revision, ((in_book ?? false) = true) as in_book, ((hidden_in_book ?? false) = true) as hidden,
    ((basis.added ?? false) = true) as added FROM ONLY type::record('sb_book_item', $key)) ?? NULL;
";

fn source(port: &dyn StorePort, item_id: &str) -> Result<Source, SbError> {
    let rows: Option<Source> = read_last(port, READ_SOURCE, json!({"item": item_id}))?;
    rows.filter(|source| voxvulgi_handoff::is_scrape_id(&source.scrape_id))
        .ok_or_else(conflict)
}

fn link(port: &dyn StorePort, item_id: &str, subject: &str) -> Result<BookLink, SbError> {
    let row: Option<StoredLink> =
        read_last(port, READ_LINK, json!({"key": book_key(subject, item_id)}))?;
    Ok(BookLink {
        subject_id: subject.into(),
        revision: row.as_ref().map(|value| value.revision),
        in_book: row.as_ref().is_some_and(|value| value.in_book),
        hidden: row.as_ref().is_some_and(|value| value.hidden),
        added: row.as_ref().is_some_and(|value| value.added),
    })
}

pub fn preview_move(
    port: &dyn StorePort,
    item_id: &str,
    bucket: Option<&str>,
    subject: Option<&str>,
    old_subject: Option<&str>,
) -> Result<FilingPreview, SbError> {
    if bucket.is_some_and(|id| !valid_bucket(id)) || (subject.is_none() && old_subject.is_some()) {
        return Err(SbError::invalid_input(
            "Choose an opaque bucket and its current Sourcebook subject.",
        ));
    }
    let home = source(port, item_id)?;
    let mut links = Vec::new();
    if let Some(former) = old_subject.filter(|id| Some(*id) != subject) {
        let current = link(port, item_id, former)?;
        let action = if current.revision.is_some() && !current.hidden {
            LinkAction::Hide
        } else {
            LinkAction::Unchanged
        };
        links.push(LinkPreview { current, action });
    }
    if let Some(subject) = subject {
        let current = link(port, item_id, subject)?;
        let action = if current.in_book && !current.hidden {
            LinkAction::Unchanged
        } else {
            LinkAction::AddOrReveal
        };
        links.push(LinkPreview { current, action });
    }
    Ok(FilingPreview {
        item_id: item_id.into(),
        scrape_id: home.scrape_id,
        revision: home.revision,
        from_bucket: home.bucket_id,
        to_bucket: bucket.map(str::to_owned),
        subject_id: subject.map(str::to_owned),
        old_subject_id: old_subject.map(str::to_owned),
        links,
    })
}

fn stored_move(
    port: &dyn StorePort,
    operation_id: &str,
    actor: &str,
) -> Result<Option<(super::Intent, MoveReceipt)>, SbError> {
    let rows: Vec<Value> = read_last(
        port,
        "SELECT intent, filing_receipt FROM type::record('sb_home_move', $digest);",
        json!({"digest": key(operation_id)}),
    )?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let intent = super::decode(row)?;
    if intent.request.actor != actor || intent.request.operation_id != operation_id {
        return Err(conflict());
    }
    if row["filing_receipt"].is_null() {
        Ok(None)
    } else {
        let receipt =
            serde_json::from_value(row["filing_receipt"].clone()).map_err(super::review)?;
        Ok(Some((intent, receipt)))
    }
}

pub fn move_status(
    port: &dyn StorePort,
    operation_id: &str,
    actor: &str,
) -> Result<Option<MoveReceipt>, SbError> {
    Ok(stored_move(port, operation_id, actor)?.map(|(_, receipt)| receipt))
}

pub fn move_readback(
    port: &dyn StorePort,
    root: &Path,
    operation_id: &str,
    actor: &str,
) -> Result<Option<MoveReceipt>, SbError> {
    let Some((intent, mut receipt)) = stored_move(port, operation_id, actor)? else {
        return Ok(None);
    };
    receipt.readback = Some(check_readback(port, root, &intent, &receipt)?);
    Ok(Some(receipt))
}

pub fn confirm_sorter(port: &dyn StorePort, receipt: &MoveReceipt) -> Result<(), SbError> {
    let expected = receipt.after_revision.ok_or_else(conflict)?;
    let params = json!({
        "hash": receipt.scrape_id, "digest": key(&receipt.operation_id),
        "actor": receipt.actor, "revision": expected, "bucket": receipt.to_bucket,
    });
    let mut matched = false;
    port.with_engine_write_lock(&mut || {
        matched = port
            .commit(
                r"
LET $move = type::record('sb_home_move', $digest);
LET $home = type::record('sb_home', $hash);
LET $ready = $move.finished = true AND $move.filing_receipt.after_revision = $revision
    AND $move.filing_receipt.actor = $actor AND $move.filing_receipt.scrape_id = $hash
    AND $move.filing_receipt.state IN ['committed', 'unchanged']
    AND ($home.revision ?? 0) = $revision AND ($home.bucket_id ?? NULL) = $bucket;
IF $ready {
    UPDATE $move SET filing_receipt.sorter_confirmed = true RETURN NONE;
};
RETURN $ready;
",
                params.clone(),
            )?
            .last()
            == Some(&Value::Bool(true));
        Ok(())
    })?;
    if matched {
        Ok(())
    } else {
        Err(conflict())
    }
}

fn check_readback(
    port: &dyn StorePort,
    root: &Path,
    intent: &super::Intent,
    receipt: &MoveReceipt,
) -> Result<MoveReadback, SbError> {
    let committed = matches!(receipt.state, MoveState::Committed | MoveState::Unchanged);
    let home = source(port, &receipt.item_id)?;
    let revision = receipt.after_revision.unwrap_or(receipt.before_revision);
    if home.revision > revision && receipt.state != MoveState::Pending {
        return Ok(MoveReadback::Superseded);
    }
    let relative = if committed { &intent.new } else { &intent.old };
    let bucket = if committed {
        &receipt.to_bucket
    } else {
        &receipt.from_bucket
    };
    let expected_path = |relative: &str| {
        relative
            .split('/')
            .fold(root.to_path_buf(), |dir, part| dir.join(part))
    };
    let canonical_root = root.canonicalize().map_err(super::review)?;
    let canonical_expected = relative
        .split('/')
        .fold(canonical_root, |dir, part| dir.join(part));
    if home.revision != revision
        || &home.bucket_id != bucket
        || home.scrape_id != receipt.scrape_id
        || home.store_path != *relative
        || Path::new(&home.media_path) != canonical_expected
    {
        return Ok(MoveReadback::Conflict);
    }
    if committed {
        for change in &receipt.links {
            if link(port, &receipt.item_id, &change.after.subject_id)? != change.after {
                return Ok(MoveReadback::Superseded);
            }
        }
    }
    let current = match voxvulgi_handoff::filing::resolve(root, &intent.hash, &intent.ext) {
        Ok(path) => path,
        Err(_) => return Ok(MoveReadback::Conflict),
    };
    let digest = voxvulgi_handoff::sha256_file(&current, &|| false);
    if !digest.is_ok_and(|(hash, _)| hash == intent.hash) {
        return Ok(MoveReadback::Conflict);
    }
    if (committed || receipt.state == MoveState::Pending) && current == expected_path(&intent.new) {
        Ok(MoveReadback::VerifiedAfter)
    } else if !committed && current == expected_path(&intent.old) {
        Ok(MoveReadback::VerifiedBefore)
    } else {
        Ok(MoveReadback::Conflict)
    }
}

pub fn preview_undo(
    port: &dyn StorePort,
    operation_id: &str,
    actor: &str,
) -> Result<UndoPreview, SbError> {
    let original = move_status(port, operation_id, actor)?.ok_or_else(conflict)?;
    if original.state != MoveState::Committed {
        return Err(conflict());
    }
    let mut move_preview = preview_move(
        port,
        &original.item_id,
        original.from_bucket.as_deref(),
        None,
        None,
    )?;
    if Some(move_preview.revision) != original.after_revision
        || move_preview.scrape_id != original.scrape_id
        || move_preview.from_bucket != original.to_bucket
    {
        return Err(conflict());
    }
    for changed in &original.links {
        let current = link(port, &original.item_id, &changed.after.subject_id)?;
        if current != changed.after {
            return Err(conflict());
        }
        move_preview.links.push(LinkPreview {
            current,
            action: LinkAction::Restore,
        });
    }
    Ok(UndoPreview {
        original,
        move_preview,
    })
}

pub(super) fn completed_receipt(
    port: &dyn StorePort,
    request: &Request,
    hash: &str,
) -> Result<Option<MoveReceipt>, SbError> {
    let Some(preview) = request.checked.as_ref() else {
        return Ok(None);
    };
    if preview.item_id != request.item_id
        || preview.revision != request.revision
        || preview.scrape_id != hash
        || preview.to_bucket != request.bucket_id
        || preview.subject_id != request.subject_id
        || preview.old_subject_id != request.old_subject_id
        || request.undo != request.undo_of.is_some()
    {
        return Err(conflict());
    }

    let prior = request
        .undo_of
        .as_deref()
        .map(|operation| preview_undo(port, operation, &request.actor))
        .transpose()?;
    if prior
        .as_ref()
        .is_some_and(|undo| undo.original.actor_verified != request.actor_verified.unwrap_or(false))
    {
        return Err(conflict());
    }
    let current = if let Some(ref undo) = prior {
        undo.move_preview.clone()
    } else {
        preview_move(
            port,
            &request.item_id,
            request.bucket_id.as_deref(),
            request.subject_id.as_deref(),
            request.old_subject_id.as_deref(),
        )?
    };
    if *preview != current {
        return Err(conflict());
    }
    let links = link_changes(preview, prior.as_ref().map(|undo| &undo.original))?;
    let changed = !links.is_empty() || preview.from_bucket != preview.to_bucket;
    Ok(Some(MoveReceipt {
        operation_id: request.operation_id.clone(),
        actor: request.actor.clone(),
        actor_verified: request.actor_verified.unwrap_or(false),
        state: if changed {
            MoveState::Committed
        } else {
            MoveState::Unchanged
        },
        item_id: preview.item_id.clone(),
        scrape_id: hash.into(),
        from_bucket: preview.from_bucket.clone(),
        to_bucket: preview.to_bucket.clone(),
        before_revision: preview.revision,
        after_revision: Some(preview.revision + u64::from(changed)),
        links,
        undo_of: request.undo_of.clone(),
        readback: None,
        sorter_confirmed: false,
    }))
}

pub(super) fn link_changes(
    preview: &FilingPreview,
    original: Option<&MoveReceipt>,
) -> Result<Vec<LinkChange>, SbError> {
    preview
        .links
        .iter()
        .filter_map(|row| {
            let before = row.current.clone();
            let mut after = before.clone();
            match row.action {
                LinkAction::Unchanged => return None,
                LinkAction::Hide => after.hidden = true,
                LinkAction::AddOrReveal => {
                    after.in_book = true;
                    after.hidden = false;
                    after.added = true;
                }
                LinkAction::Restore => {
                    let old = original.and_then(|r| r.links.iter().find(|c| c.after == before));
                    let Some(old) = old else {
                        return Some(Err(conflict()));
                    };
                    after.in_book = old.before.in_book;
                    after.hidden = old.before.hidden;
                    after.added = old.before.added;
                }
            }
            let revision = before.revision.unwrap_or(0);
            if revision >= i64::MAX as u64 {
                return Some(Err(conflict()));
            }
            after.revision = Some(revision + 1);
            Some(Ok(LinkChange { before, after }))
        })
        .collect()
}

const MATCH_LINKS: &str = r"
LET $valid_links = $book_fence.map(|$check| {
    LET $row = SELECT * FROM ONLY type::record('sb_book_item', $check.key);
    RETURN IF $check.current.revision = NULL { ($row = NONE) } ELSE {
        ($row.rev ?? 0) = $check.current.revision
        AND ($row.in_book ?? false) = $check.current.in_book
        AND ($row.hidden_in_book ?? false) = $check.current.hidden
        AND ($row.basis.added ?? false) = $check.current.added
    };
});
LET $can_check = $can_move AND ($home.bucket_id ?? NULL) = $from_bucket
    AND !$valid_links.any(|$valid| $valid != true);
";

pub(super) fn statement(body: &str) -> String {
    format!("{}{MATCH_LINKS}{body}", super::CHECK)
}

pub(super) const RESERVE: &str = r"
LET $ready = $can_check AND ($home.pending ?? '') = '' AND $move_row.intent = NONE;
IF $ready {
    CREATE $move_row SET intent = string::slice($payload, 1), finished = false, filing_receipt = $pending_receipt RETURN NONE;
    UPSERT $home SET pending = $digest, store_path = string::slice($prev, 1), revision = $expected RETURN NONE;
};
RETURN $ready;
";

pub(super) const CURRENT: &str = r"
RETURN $can_check AND $home.pending = $digest AND $move_row.finished = false
    AND ($move_row.cancelling ?? false) = false;
";

pub(super) const BEGIN_CANCEL: &str = r"
LET $ready = $can_restore AND ($home.bucket_id ?? NULL) = $from_bucket
    AND $home.pending = $digest AND $move_row.finished = false
    AND (!$can_check OR $move_row.cancelling = true);
IF $ready {
    UPDATE $move_row SET cancelling = true RETURN NONE;
};
RETURN $ready;
";

pub(super) const FINISH_CANCEL: &str = r"
LET $ready = $can_restore AND ($home.bucket_id ?? NULL) = $from_bucket
    AND $home.pending = $digest AND $move_row.finished = false AND $move_row.cancelling = true;
IF $ready {
    UPDATE $home SET pending = NULL RETURN NONE;
    UPDATE $move_row SET finished = true, filing_receipt = $cancelled_receipt RETURN NONE;
};
RETURN $ready;
";

pub(super) const FINISH: &str = r"
LET $ready = $can_check AND $home.pending = $digest AND $move_row.finished = false
    AND ($move_row.cancelling ?? false) = false;
IF $ready {
    LET $lib = $items[0].id;
    IF $old_path != $new_path {
        UPDATE $lib SET media_path = $new_path RETURN NONE;
        UPDATE sb_fetched SET store_path = string::slice($dest, 1), rev = rev + 1 WHERE scrape_id = $hash RETURN NONE;
    };
    FOR $change IN $book_changes {
        LET $next = $change.after;
        LET $created = $items[0].created_at_ms;
        UPSERT type::record('sb_book_item', $change.key) SET
            subject_id = $next.subject_id, item_id = $item,
            basis = object::extend(basis ?? { sources: [], group_sources: [] }, { added: $next.added }),
            in_book = $next.in_book, hidden_in_book = $next.hidden, rev = $next.revision,
            item_created_at_ms = item_created_at_ms ?? $created, created_at_ms = created_at_ms ?? $created,
            book_when_ms = book_when_ms ?? upload_at_ms ?? $created,
            when_basis = when_basis ?? IF upload_at_ms != NONE AND upload_at_ms != NULL { 'upload' } ELSE { 'download' },
            field_save = object::extend(field_save ?? {}, $change.field_saves),
            last_op_id = NONE, last_op_hash = NONE RETURN NONE;
    };
    UPDATE $home SET revision = $completed_receipt.after_revision, pending = NULL, bucket_id = $bucket,
        store_path = string::slice($dest, 1) RETURN NONE;
    UPDATE $move_row SET finished = true, filing_receipt = $completed_receipt RETURN NONE;
};
RETURN $ready;
";
