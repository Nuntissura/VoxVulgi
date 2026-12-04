//! The one Sourcebook command registry (decision registry): `/agent/command` and the window
//! command `sourcebook_invoke` both dispatch here, always off the window thread.

use serde_json::{json, Value};
use voxvulgi_kernel::{CommandDescriptor, Effect, ErrorCode, SbError};

use crate::port_ext::text;
use crate::{collections, facial, gallery, items, journal_service, proof, restore_host, CommandRequest, Host, ProfileKind};

const fn d(name: &'static str, effect: Effect, max_input_bytes: usize, summary: &'static str) -> CommandDescriptor {
    CommandDescriptor { name, effect, max_input_bytes, summary }
}

pub(crate) const DESCRIPTORS: &[CommandDescriptor] = &[
    d("sourcebook.gallery.page", Effect::Read, 4 * 1024 * 1024,
        "One gallery page, newest first: {view, cursor, limit, favourite_ids?, query?}; rows plus next_cursor, never a total."),
    d("sourcebook.gallery.count", Effect::Read, 4 * 1024 * 1024,
        "The total of a gallery view, asked after the first page: {view, favourite_ids?, query?}; {total, exact}."),
    d("sourcebook.gallery.rows", Effect::Read, 8 * 1024,
        "Full rows (every library field) for up to 50 item ids, for tiles in view and the viewer: {item_ids, query?}."),
    d("sourcebook.item.get", Effect::Read, 4 * 1024,
        "An item's note and Hide everywhere state: {item_id}."),
    d("sourcebook.note.set", Effect::Write, 256 * 1024,
        "Save the note under an item: {item_id, text, expected_rev}; operation_id required."),
    d("sourcebook.item.hidden.set", Effect::Write, 64 * 1024,
        "Hide everywhere or show again: {item_ids (1 to 200), hidden}; operation_id required."),
    d("sourcebook.operation.cancel", Effect::Read, 1024,
        "Cancel a save still waiting to start: {operation_id}."),
    d("sourcebook.journal.status", Effect::Read, 1024,
        "The safety copy: folders, last line, mirror, whether saves are on."),
    d("sourcebook.journal.verify", Effect::Read, 1024,
        "Replay the safety copy and compare it with every Sourcebook row (read-only)."),
    d("sourcebook.restore.preview", Effect::Read, 16 * 1024,
        "Preview a restore from a safety copy folder, writing nothing: {source_dir, pictures_dir?, path_prefixes?, allow_partial?}; {run_id}."),
    d("sourcebook.restore.run", Effect::Write, 16 * 1024,
        "Restore what this profile lacks from a safety copy folder, never overwriting: as the preview; operation_id required (the run id); {run_id}."),
    d("sourcebook.facial.preview", Effect::Read, 4 * 1024 * 1024,
        "Count the pictures a Facial folder of the gallery view would hold: {view, query?, favourite_ids?}."),
    d("sourcebook.facial.make", Effect::Write, 4 * 1024 * 1024,
        "Make the Facial folder of the gallery view's pictures: {view, query?, favourite_ids?, verify?}; operation_id required (the run id); {run_id}."),
    d("sourcebook.removed.check", Effect::Write, 1024,
        "Mark items whose library row was deleted as removed, now: {}; operation_id required; {run_id}."),
    d("sourcebook.pictures.hash", Effect::Write, 1024,
        "Give pictures without a scrape id one, now: {max_files? 1 to 20000}; operation_id required; {run_id}."),
    d("sourcebook.run.status", Effect::Read, 1024,
        "A restore, preview, Facial or upkeep run: {run_id}; or the last 20 with {run_id: null}."),
    d("sourcebook.run.cancel", Effect::Read, 1024,
        "Cancel a run; it stops after its current chunk or file: {run_id}."),
    d("sourcebook.proof.hold_lock", Effect::Proof, 1024,
        "Proof only: hold the save lock or the engine write lock for up to 60 s: {lock, ms}."),
    // WP-0360 (VV-0360-TD-026): tags and albums.
    d("sourcebook.tags.list", Effect::Read, 1024,
        "Tags or albums with their item counts: {kind: tag|album|null, include_retired?, with_counts?}; {tags, elapsed_ms}."),
    d("sourcebook.tag.define", Effect::Write, 4 * 1024,
        "Make a tag or album, or rename one: {tag_id: null|id, kind (new only), name, expected_rev}; operation_id required."),
    d("sourcebook.tags.set", Effect::Write, 64 * 1024,
        "Add or remove a tag or album on 1 to 200 items: {tag_id, item_ids, linked, place?}; operation_id required."),
    d("sourcebook.tag.move", Effect::Write, 4 * 1024,
        "Move a picture inside an album: {tag_id, item_id, to: start|end|{after}|{before}, expected_rev}; operation_id required."),
    d("sourcebook.tag.retire", Effect::Write, 4 * 1024,
        "Delete a tag or album, or merge it into another of the same kind: {tag_id, into_tag_id: null|id}; operation_id required (the run id); {run_id}."),
    d("sourcebook.bulk.apply", Effect::Write, 4 * 1024 * 1024,
        "Tag or untag a selection (up to 2000) or the current view (up to 20000): {action: link|unlink, tag_id, target: {item_ids}|{view}}; operation_id required (the run id); {run_id}."),
    d("sourcebook.bulk.undo", Effect::Write, 1024,
        "Undo a bulk, delete, merge or respace run of this session: {run_id}; operation_id required (the undo run id); {run_id}."),
];

pub(crate) fn descriptor(name: &str) -> Option<&'static CommandDescriptor> {
    DESCRIPTORS.iter().find(|d| d.name == name)
}

fn served_on(profile: ProfileKind, descriptor: &CommandDescriptor) -> bool {
    descriptor.effect != Effect::Proof || profile == ProfileKind::Headless
}

pub(crate) fn listed(profile: ProfileKind, actions_enabled: bool) -> Vec<CommandDescriptor> {
    DESCRIPTORS.iter().filter(|d| served_on(profile, d) && (actions_enabled || !d.effect.mutates())).copied().collect()
}

/// Checks that do not need the store: known command, size, profile, operation id.
pub(crate) fn admit(profile: ProfileKind, request: &CommandRequest) -> Result<&'static CommandDescriptor, SbError> {
    let descriptor = descriptor(&request.command).ok_or_else(|| SbError::invalid_input(format!(
        "Unknown Sourcebook command {}; GET /agent/capabilities lists sourcebook_commands.", request.command,
    )))?;
    if !served_on(profile, descriptor) {
        return Err(SbError::new(ErrorCode::NotPermitted, "This proof command runs only on an isolated --agent-headless profile."));
    }
    let bytes = serde_json::to_vec(&request.input).map(|v| v.len()).unwrap_or(usize::MAX);
    if bytes > descriptor.max_input_bytes {
        return Err(SbError::new(ErrorCode::TooLarge, format!(
            "The input of {} is {bytes} bytes; send at most {}.", descriptor.name, descriptor.max_input_bytes,
        )));
    }
    if !(request.input.is_object() || request.input.is_null()) {
        return Err(SbError::invalid_input("Send the command input as a JSON object."));
    }
    if descriptor.effect == Effect::Write {
        items::require_operation(request.operation_id.as_deref())?;
    }
    Ok(descriptor)
}

pub(crate) fn dispatch(host: &Host, request: CommandRequest) -> Result<Value, SbError> {
    let descriptor = admit(host.profile, &request)?;
    let _in_flight = host.enter_command()?;
    let input = if request.input.is_null() { json!({}) } else { request.input.clone() };
    let actor = request.actor.trim();
    let actor = if actor.is_empty() { "operator" } else { actor };
    match descriptor.name {
        "sourcebook.gallery.page" => gallery::page(host, &input),
        "sourcebook.gallery.count" => gallery::count(host, &input),
        "sourcebook.gallery.rows" => gallery::full_rows(host, &input),
        "sourcebook.item.get" => items::item_get(host, &input),
        "sourcebook.note.set" => {
            let op = items::require_operation(request.operation_id.as_deref())?;
            items::note_set(host, &input, &op, actor, request.actor_verified, &request.cancel)
        }
        "sourcebook.item.hidden.set" => {
            let op = items::require_operation(request.operation_id.as_deref())?;
            items::hidden_set(host, &input, &op, actor, request.actor_verified, &request.cancel)
        }
        "sourcebook.operation.cancel" => {
            let op = text(&input, "operation_id").filter(|t| !t.is_empty())
                .ok_or_else(|| SbError::invalid_input("Send the operation_id of the save to cancel."))?;
            let (cancelled, state) = host.operations.cancel(&op.to_ascii_lowercase());
            Ok(json!({"cancelled": cancelled, "state": state}))
        }
        "sourcebook.journal.status" => Ok(journal_service::status(host)),
        "sourcebook.journal.verify" => journal_service::verify(host),
        "sourcebook.restore.preview" => restore_host::restore(host, &input, None, true),
        "sourcebook.restore.run" => {
            let op = items::require_operation(request.operation_id.as_deref())?;
            restore_host::restore(host, &input, Some(&op), false)
        }
        "sourcebook.facial.preview" => facial::preview(host, &input),
        "sourcebook.facial.make" => facial::make(host, &input, &items::require_operation(request.operation_id.as_deref())?),
        "sourcebook.removed.check" => restore_host::removed_check(host, &items::require_operation(request.operation_id.as_deref())?),
        "sourcebook.pictures.hash" => restore_host::pictures_hash(host, &input, &items::require_operation(request.operation_id.as_deref())?),
        "sourcebook.run.status" => host.runs.status(text(&input, "run_id").filter(|t| !t.is_empty())),
        "sourcebook.run.cancel" => {
            let run = text(&input, "run_id").filter(|t| !t.is_empty())
                .ok_or_else(|| SbError::invalid_input("Send the run_id of the run to cancel."))?;
            Ok(host.runs.cancel(run))
        }
        "sourcebook.proof.hold_lock" => proof::hold_lock(host, &input),
        "sourcebook.tags.list" => collections::list(host, &input),
        name if descriptor.effect == Effect::Write => {
            let op = items::require_operation(request.operation_id.as_deref())?;
            let (verified, cancel) = (request.actor_verified, &request.cancel);
            match name {
                "sourcebook.tag.define" => collections::define(host, &input, &op, actor, verified, cancel),
                "sourcebook.tags.set" => collections::set(host, &input, &op, actor, verified, cancel),
                "sourcebook.tag.move" => collections::move_item(host, &input, &op, actor, verified, cancel),
                "sourcebook.tag.retire" => collections::retire(host, &input, &op, actor, verified),
                "sourcebook.bulk.apply" => collections::bulk_apply(host, &input, &op, actor, verified),
                "sourcebook.bulk.undo" => collections::undo(host, &input, &op, actor, verified),
                _ => Err(SbError::invalid_input("Unknown Sourcebook command.")),
            }
        }
        _ => Err(SbError::invalid_input("Unknown Sourcebook command.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxvulgi_kernel::CancelFlag;

    fn request(command: &str, input: Value, op: Option<&str>) -> CommandRequest {
        CommandRequest {
            command: command.into(), input, operation_id: op.map(str::to_owned), actor: "operator".into(),
            actor_verified: true, surface: crate::Surface::Bridge, cancel: CancelFlag::new(),
        }
    }

    #[test]
    fn wp0359_registry_effects_and_names() {
        let names: Vec<&str> = DESCRIPTORS.iter().map(|d| d.name).collect();
        assert_eq!(names, [
            "sourcebook.gallery.page", "sourcebook.gallery.count", "sourcebook.gallery.rows", "sourcebook.item.get", "sourcebook.note.set",
            "sourcebook.item.hidden.set", "sourcebook.operation.cancel", "sourcebook.journal.status",
            "sourcebook.journal.verify", "sourcebook.restore.preview", "sourcebook.restore.run", "sourcebook.facial.preview",
            "sourcebook.facial.make", "sourcebook.removed.check", "sourcebook.pictures.hash", "sourcebook.run.status",
            "sourcebook.run.cancel", "sourcebook.proof.hold_lock", "sourcebook.tags.list", "sourcebook.tag.define",
            "sourcebook.tags.set", "sourcebook.tag.move", "sourcebook.tag.retire", "sourcebook.bulk.apply", "sourcebook.bulk.undo",
        ]);
        for d in DESCRIPTORS {
            assert!(d.name.starts_with("sourcebook.") && d.summary.ends_with('.') && d.max_input_bytes > 0, "{}", d.name);
            assert_eq!(Host::serves(d.name), true);
            assert_eq!(Host::mutates(d.name), matches!(d.effect, Effect::Write | Effect::Proof), "{}", d.name);
        }
        let writes: Vec<&str> = DESCRIPTORS.iter().filter(|d| d.effect == Effect::Write).map(|d| d.name).collect();
        assert_eq!(writes, ["sourcebook.note.set", "sourcebook.item.hidden.set", "sourcebook.restore.run", "sourcebook.facial.make",
            "sourcebook.removed.check", "sourcebook.pictures.hash", "sourcebook.tag.define", "sourcebook.tags.set", "sourcebook.tag.move",
            "sourcebook.tag.retire", "sourcebook.bulk.apply", "sourcebook.bulk.undo"]);
        assert!(!Host::serves("jobs_list") && !Host::mutates("jobs_list") && !Host::serves(""));
        // A write without an operation id is refused before anything runs.
        let error = admit(ProfileKind::Installed, &request("sourcebook.note.set", json!({}), None)).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidInput);
        assert_eq!(admit(ProfileKind::Installed, &request("sourcebook.note.set", json!({}), Some("not-a-uuid"))).unwrap_err().code, ErrorCode::InvalidInput);
        assert!(admit(ProfileKind::Installed, &request("sourcebook.note.set", json!({}), Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4"))).is_ok());
        // Reads need none; size and shape are checked.
        assert!(admit(ProfileKind::Installed, &request("sourcebook.journal.status", Value::Null, None)).is_ok());
        let big = json!({"item_id": "x".repeat(5000)});
        assert_eq!(admit(ProfileKind::Installed, &request("sourcebook.item.get", big, None)).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(admit(ProfileKind::Installed, &request("sourcebook.item.get", json!([1]), None)).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(admit(ProfileKind::Installed, &request("sourcebook.nope", json!({}), None)).unwrap_err().code, ErrorCode::InvalidInput);
    }

    #[test]
    fn wp0359_proof_command_only_headless() {
        let hold = request("sourcebook.proof.hold_lock", json!({"lock": "save", "ms": 1}), None);
        for profile in [ProfileKind::Installed, ProfileKind::InstalledProof] {
            assert_eq!(admit(profile, &hold).unwrap_err().code, ErrorCode::NotPermitted, "{profile:?}");
            assert!(listed(profile, true).iter().all(|d| d.effect != Effect::Proof), "{profile:?}");
        }
        assert!(admit(ProfileKind::Headless, &hold).is_ok());
        assert!(listed(ProfileKind::Headless, true).iter().any(|d| d.name == "sourcebook.proof.hold_lock"));
        // Without actions_enabled only reads are listed.
        let reads = listed(ProfileKind::Headless, false);
        assert!(reads.iter().all(|d| d.effect == Effect::Read));
        assert_eq!(reads.len(), 12);
        assert_eq!(listed(ProfileKind::Installed, true).len(), 24);
    }

    #[test]
    fn wp0364_registry_new_commands() {
        let effect = |name: &str| descriptor(name).map(|d| d.effect);
        for name in ["sourcebook.restore.preview", "sourcebook.facial.preview", "sourcebook.run.status", "sourcebook.run.cancel"] {
            assert_eq!(effect(name), Some(Effect::Read), "{name}");
        }
        for name in ["sourcebook.restore.run", "sourcebook.facial.make", "sourcebook.removed.check", "sourcebook.pictures.hash"] {
            assert_eq!(effect(name), Some(Effect::Write), "{name}");
            // Write commands follow actions_enabled and need an operation id.
            assert!(!listed(ProfileKind::Installed, false).iter().any(|d| d.name == name));
            assert_eq!(admit(ProfileKind::Installed, &request(name, json!({}), None)).unwrap_err().code, ErrorCode::InvalidInput);
        }
        assert!(listed(ProfileKind::Installed, false).iter().any(|d| d.name == "sourcebook.restore.preview"));
    }

    #[test]
    fn wp0360_registry_new_commands_and_counts() {
        let effect = |name: &str| descriptor(name).map(|d| d.effect);
        assert_eq!(effect("sourcebook.tags.list"), Some(Effect::Read));
        let writes = ["sourcebook.tag.define", "sourcebook.tags.set", "sourcebook.tag.move", "sourcebook.tag.retire",
            "sourcebook.bulk.apply", "sourcebook.bulk.undo"];
        for name in writes {
            assert_eq!(effect(name), Some(Effect::Write), "{name}");
            assert!(!listed(ProfileKind::Installed, false).iter().any(|d| d.name == name), "{name} follows actions_enabled");
            assert_eq!(admit(ProfileKind::Installed, &request(name, json!({}), None)).unwrap_err().code, ErrorCode::InvalidInput, "{name}");
        }
        // 1 new read and 6 new writes (A24); a 2,000-id selection fits the bulk input limit.
        assert_eq!(DESCRIPTORS.iter().filter(|d| d.effect == Effect::Write).count(), 12);
        let selection: Vec<String> = (0..2_000).map(|i| format!("{:08x}-0000-4000-8000-{:012x}", i, i)).collect();
        let input = json!({"action": "link", "tag_id": selection[0], "target": {"item_ids": selection}});
        assert!(admit(ProfileKind::Installed, &request("sourcebook.bulk.apply", input, Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4"))).is_ok());
    }
}
