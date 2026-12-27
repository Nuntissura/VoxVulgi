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
    assert_eq!(reads.len(), 42);
    assert_eq!(listed(ProfileKind::Installed, true).len(), 92);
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
    assert_eq!((installed.iter().filter(|d| d.effect == Effect::Read).count(), installed.iter().filter(|d| d.effect == Effect::Write).count()), (42, 50));
    let links: Vec<Value> = (0..64).map(|i| json!({"service": "youtube", "profile_link": format!("https://www.youtube.com/@channel_name_{i:03}/videos")})).collect();
    let input = json!({"subject_id": "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4", "profile_links": links, "linked": true});
    assert!(admit(ProfileKind::Installed, &request("sourcebook.source.link", input, Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4"))).is_ok());
}
