//! The one Sourcebook command registry (decision registry): `/agent/command` and the window
//! command `sourcebook_invoke` both dispatch here, always off the window thread.

use serde_json::{json, Value};
use voxvulgi_kernel::{CommandDescriptor, Effect, ErrorCode, SbError};

use crate::port_ext::text;
use crate::{collections, facial, gallery, items, journal_service, proof, restore_host, subjects, CommandRequest, Host, ProfileKind};

pub(crate) use voxvulgi_sourcebook::commands::DESCRIPTORS;

pub(crate) fn all() -> impl Iterator<Item = &'static CommandDescriptor> {
    DESCRIPTORS.iter().chain(voxvulgi_adopt::DESCRIPTORS).chain(voxvulgi_calendar_io::DESCRIPTORS).chain(voxvulgi_walks::DESCRIPTORS).chain(voxvulgi_walks::AGENT_DESCRIPTORS).chain(voxvulgi_gates::DESCRIPTORS).chain(voxvulgi_toolbox::DESCRIPTORS).chain(voxvulgi_pictures::DESCRIPTORS)
}

pub(crate) fn descriptor(name: &str) -> Option<&'static CommandDescriptor> { all().find(|d| d.name == name) }

fn served_on(profile: ProfileKind, descriptor: &CommandDescriptor) -> bool { descriptor.effect != Effect::Proof || profile == ProfileKind::Headless }

pub(crate) fn listed(profile: ProfileKind, actions_enabled: bool) -> Vec<CommandDescriptor> {
    all().filter(|d| d.name != voxvulgi_toolbox::FETCH_LIVE && d.name != voxvulgi_pictures::REJECT && served_on(profile, d) && (actions_enabled || !d.effect.mutates())).copied().collect()
}

/// Checks that do not need the store: known command, size, profile, operation id.
pub(crate) fn admit(profile: ProfileKind, request: &CommandRequest) -> Result<&'static CommandDescriptor, SbError> {
    let descriptor = descriptor(&request.command).ok_or_else(|| SbError::invalid_input(format!(
        "Unknown Sourcebook command {}; GET /agent/capabilities lists sourcebook_commands.", request.command,
    )))?;
    if descriptor.name == voxvulgi_toolbox::FETCH_LIVE && (profile != ProfileKind::Installed || request.surface != crate::Surface::Window) {
        return Err(SbError::new(ErrorCode::NotPermitted, "Change live access in the installed app’s Options."));
    }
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
    if descriptor.effect == Effect::Write { items::require_operation(request.operation_id.as_deref())?; }
    if request.actor_verified && request.surface == crate::Surface::Bridge && descriptor.name == "sourcebook.subject.define" {
        voxvulgi_subjects::plan::check_seat_create(&request.input)?;
    }
    if request.actor_verified && request.surface == crate::Surface::Bridge
        && descriptor.name == "sourcebook.member.set" && request.input["linked"] != true
    {
        return Err(SbError::new(ErrorCode::NotPermitted, "A seat can only add group membership."));
    }
    Ok(descriptor)
}

pub(crate) fn dispatch(host: &Host, request: CommandRequest) -> Result<Value, SbError> {
    let descriptor = admit(host.profile, &request)?;
    let _in_flight = host.enter_command()?;
    let input = if request.input.is_null() { json!({}) } else { request.input.clone() };
    let actor = request.actor.trim();
    let actor = if actor.is_empty() { "operator" } else { actor };
    let window = request.surface == crate::Surface::Window;
    match descriptor.name {
        voxvulgi_toolbox::SEARCH_PICTURES => crate::search::pictures(host, &request, &input, actor, window),
        voxvulgi_toolbox::SEARCH_VIDEOS | voxvulgi_toolbox::QUEUE_VIDEO => crate::videos::dispatch(host, &request, &input),
        voxvulgi_pictures::GET => crate::fetch::pictures(host, &request, &input, actor, window),
        voxvulgi_pictures::REJECT if window => voxvulgi_pictures::filing::reject(host.port(), &subjects::HostSync(host, "operator", true, Default::default()), &input),
        voxvulgi_pictures::REJECT => Err(SbError::new(ErrorCode::NotPermitted, "Only the operator’s window can withdraw a seat’s day.")),
        voxvulgi_pictures::REVIEW => voxvulgi_pictures::review::apply(host.port(), &input, actor, request.actor_verified, window, voxvulgi_kernel::now_ms()),
        "sourcebook.status" | "sourcebook.lookup" => crate::walks::agent_dispatch(host, &request, &input),
        name if name.starts_with("sourcebook.adopt.") => crate::adopt::dispatch(host, &request, &input, actor),
        name if name.starts_with("sourcebook.calendar.") => crate::calendar::dispatch(host, &request, &input, actor),
        name if name.starts_with("sourcebook.depth.") => crate::walks::dispatch(host, &request, &input, actor),
        "sourcebook.fetch.start" => crate::fetch::start(host, &request, &input),
        name if voxvulgi_toolbox::serves(name) => crate::fetch::toolbox(host, &subjects::HostSync(host, actor, request.actor_verified, Default::default()), name, &input, request.surface == crate::Surface::Window, &request.cancel),
        "sourcebook.gallery.page" => gallery::page(host, &input),
        "sourcebook.gallery.count" => gallery::count(host, &input),
        "sourcebook.gallery.rows" => gallery::full_rows(host, &input),
        "sourcebook.item.get" => items::item_get(host, &input),
        "sourcebook.operation.cancel" => {
            let op = text(&input, "operation_id").filter(|t| !t.is_empty())
                .ok_or_else(|| SbError::invalid_input("Send the operation_id of the save to cancel."))?;
            let (cancelled, state) = host.operations.cancel(&op.to_ascii_lowercase());
            Ok(json!({"cancelled": cancelled, "state": state}))
        }
        "sourcebook.journal.status" => Ok(journal_service::status(host)),
        "sourcebook.journal.verify" => journal_service::verify(host),
        "sourcebook.restore.preview" => restore_host::restore(host, &input, None, true),
        "sourcebook.restore.run" => restore_host::restore(host, &input, Some(&items::require_operation(request.operation_id.as_deref())?), false),
        "sourcebook.facial.preview" => facial::preview(host, &input),
        "sourcebook.facial.make" => facial::make(host, &input, &items::require_operation(request.operation_id.as_deref())?),
        "sourcebook.removed.check" => restore_host::removed_check(host, &items::require_operation(request.operation_id.as_deref())?),
        "sourcebook.pictures.hash" => restore_host::pictures_hash(host, &input, &items::require_operation(request.operation_id.as_deref())?),
        "sourcebook.run.status" => {
            let id = text(&input, "run_id").filter(|t| !t.is_empty());
            if (!window && request.actor_verified) || id.is_some_and(|s| s.starts_with("run_")) {
                voxvulgi_pictures::status(host.port(), id.unwrap_or_default(), actor, !window && request.actor_verified)
            } else { host.runs.status(id) }
        }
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
                "sourcebook.note.set" => items::note_set(host, &input, &op, actor, verified, cancel),
                "sourcebook.item.hidden.set" => items::hidden_set(host, &input, &op, actor, verified, cancel),
                "sourcebook.tag.define" => collections::define(host, &input, &op, actor, verified, cancel),
                "sourcebook.tags.set" => collections::set(host, &input, &op, actor, verified, cancel),
                "sourcebook.tag.move" => collections::move_item(host, &input, &op, actor, verified, cancel),
                "sourcebook.tag.retire" => collections::retire(host, &input, &op, actor, verified),
                "sourcebook.bulk.apply" => collections::bulk_apply(host, &input, &op, actor, verified),
                "sourcebook.bulk.undo" => collections::undo(host, &input, &op, actor, verified),
                "sourcebook.subject.define" => subjects::define(host, &input, &op, actor, verified, cancel),
                "sourcebook.subject.retire" => subjects::retire(host, &input, &op, actor, verified),
                "sourcebook.member.set" => subjects::member_set(host, &input, &op, actor, verified, cancel, verified && !window),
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
#[path = "../tests/unit/registry.rs"]
mod tests;
