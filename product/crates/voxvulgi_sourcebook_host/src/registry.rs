//! The one Sourcebook command registry (decision registry): `/agent/command` and the window
//! command `sourcebook_invoke` both dispatch here, always off the window thread.

use serde_json::{json, Value};
use voxvulgi_kernel::{CommandDescriptor, Effect, ErrorCode, SbError};

use crate::port_ext::text;
use crate::{collections, facial, gallery, items, journal_service, proof, restore_host, subjects, CommandRequest, Host, ProfileKind};

pub(crate) use voxvulgi_sourcebook::commands::DESCRIPTORS;

/// The tables: voxvulgi_sourcebook's, voxvulgi_adopt's five commands (WP-0365), the calendar's 26 (WP-0362,
/// voxvulgi_calendar_io), the four colour commands (WP-0363), then this packet's fetch start command (WP-0367).
pub(crate) fn all() -> impl Iterator<Item = &'static CommandDescriptor> {
    DESCRIPTORS.iter().chain(voxvulgi_adopt::DESCRIPTORS).chain(voxvulgi_calendar_io::DESCRIPTORS).chain(voxvulgi_walks::DESCRIPTORS).chain(voxvulgi_walks::AGENT_DESCRIPTORS).chain(voxvulgi_gates::DESCRIPTORS)
}

pub(crate) fn descriptor(name: &str) -> Option<&'static CommandDescriptor> {
    all().find(|d| d.name == name)
}

fn served_on(profile: ProfileKind, descriptor: &CommandDescriptor) -> bool {
    descriptor.effect != Effect::Proof || profile == ProfileKind::Headless
}

pub(crate) fn listed(profile: ProfileKind, actions_enabled: bool) -> Vec<CommandDescriptor> {
    all().filter(|d| served_on(profile, d) && (actions_enabled || !d.effect.mutates())).copied().collect()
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
        "sourcebook.status" | "sourcebook.lookup" => crate::walks::agent_dispatch(host, &request, &input),
        name if name.starts_with("sourcebook.adopt.") => crate::adopt::dispatch(host, &request, &input, actor),
        name if name.starts_with("sourcebook.calendar.") => crate::calendar::dispatch(host, &request, &input, actor),
        name if name.starts_with("sourcebook.depth.") => crate::walks::dispatch(host, &request, &input, actor),
        "sourcebook.fetch.start" => crate::fetch::start(host, &request, &input),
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
        "sourcebook.subjects.list" => subjects::list(host, &input),
        "sourcebook.subject.get" => subjects::get(host, &input),
        "sourcebook.subscriptions.list" => subjects::subscriptions_list(host, &input),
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
                "sourcebook.subject.define" => subjects::define(host, &input, &op, actor, verified, cancel),
                "sourcebook.subject.retire" => subjects::retire(host, &input, &op, actor, verified),
                "sourcebook.member.set" => subjects::member_set(host, &input, &op, actor, verified, cancel),
                "sourcebook.source.link" => subjects::source_link(host, &input, &op, actor, verified, cancel),
                "sourcebook.book.sync" => subjects::sync_start(host, &input, &op, actor, verified),
                "sourcebook.book.set" => subjects::book_set(host, &input, &op, actor, verified, cancel),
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
            "sourcebook.subjects.list", "sourcebook.subject.get", "sourcebook.subscriptions.list", "sourcebook.subject.define",
            "sourcebook.subject.retire", "sourcebook.member.set", "sourcebook.source.link", "sourcebook.book.sync", "sourcebook.book.set",
        ]);
        for d in DESCRIPTORS {
            assert!(d.name.starts_with("sourcebook.") && d.summary.ends_with('.') && d.max_input_bytes > 0, "{}", d.name);
            assert_eq!(Host::serves(d.name), true);
            assert_eq!(Host::mutates(d.name), matches!(d.effect, Effect::Write | Effect::Proof), "{}", d.name);
        }
        let writes: Vec<&str> = DESCRIPTORS.iter().filter(|d| d.effect == Effect::Write).map(|d| d.name).collect();
        assert_eq!(writes, ["sourcebook.note.set", "sourcebook.item.hidden.set", "sourcebook.restore.run", "sourcebook.facial.make",
            "sourcebook.removed.check", "sourcebook.pictures.hash", "sourcebook.tag.define", "sourcebook.tags.set", "sourcebook.tag.move",
            "sourcebook.tag.retire", "sourcebook.bulk.apply", "sourcebook.bulk.undo", "sourcebook.subject.define", "sourcebook.subject.retire",
            "sourcebook.member.set", "sourcebook.source.link", "sourcebook.book.sync", "sourcebook.book.set"]);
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
        assert_eq!(reads.len(), 35);
        assert_eq!(listed(ProfileKind::Installed, true).len(), 71);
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
        assert_eq!(DESCRIPTORS.iter().filter(|d| d.effect == Effect::Write).count(), 18);
        let selection: Vec<String> = (0..2_000).map(|i| format!("{:08x}-0000-4000-8000-{:012x}", i, i)).collect();
        let input = json!({"action": "link", "tag_id": selection[0], "target": {"item_ids": selection}});
        assert!(admit(ProfileKind::Installed, &request("sourcebook.bulk.apply", input, Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4"))).is_ok());
    }

    #[test]
    fn wp0361_registry_new_commands_and_counts() {
        // 3 new reads and 6 new writes (A30); 15 reads and 18 writes listed with actions on.
        let effect = |name: &str| descriptor(name).map(|d| d.effect);
        for name in ["sourcebook.subjects.list", "sourcebook.subject.get", "sourcebook.subscriptions.list"] {
            assert_eq!(effect(name), Some(Effect::Read), "{name}");
        }
        for name in ["sourcebook.subject.define", "sourcebook.subject.retire", "sourcebook.member.set", "sourcebook.source.link",
            "sourcebook.book.sync", "sourcebook.book.set"] {
            assert_eq!(effect(name), Some(Effect::Write), "{name}");
            assert!(!listed(ProfileKind::Installed, false).iter().any(|d| d.name == name), "{name} follows actions_enabled");
            assert_eq!(admit(ProfileKind::Installed, &request(name, json!({}), None)).unwrap_err().code, ErrorCode::InvalidInput, "{name}");
        }
        let installed = listed(ProfileKind::Installed, true);
        assert_eq!((installed.iter().filter(|d| d.effect == Effect::Read).count(), installed.iter().filter(|d| d.effect == Effect::Write).count()), (35, 36));
        let links: Vec<Value> = (0..64).map(|i| json!({"service": "youtube", "profile_link": format!("https://www.youtube.com/@channel_name_{i:03}/videos")})).collect();
        let input = json!({"subject_id": "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4", "profile_links": links, "linked": true});
        assert!(admit(ProfileKind::Installed, &request("sourcebook.source.link", input, Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4"))).is_ok());
    }
}
