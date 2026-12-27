//! WP-0363 MT-04 registry tests without a store (A32): the four `sourcebook.depth.*` commands with
//! their effects, the listed counts 42 reads, 92 bridge commands and (42, 50) through (WP-0382)
//! `Host::descriptors_for`, and the host's source wiring (the fourth descriptor table, the one
//! dispatch line, the schema step order). The refusal of a write without an operation id needs a
//! host and is in store_walks.rs.

use voxvulgi_sourcebook_host::{CommandDescriptor, Effect, Host, ProfileKind};

const NEW: [(&str, Effect); 4] = [
    ("sourcebook.depth.event", Effect::Read), ("sourcebook.depth.sources", Effect::Read),
    ("sourcebook.depth.out_of_reach", Effect::Read), ("sourcebook.depth.check", Effect::Write),
];

#[test]
fn wp0363_registry_names_effects_and_counts() {
    let all = Host::descriptors();
    for (name, effect) in NEW {
        let found: Vec<_> = all.iter().filter(|d| d.name == name).collect();
        assert_eq!(found.len(), 1, "{name} listed once");
        assert_eq!(found[0].effect, effect, "{name}");
        assert!(found[0].summary.ends_with('.') && found[0].max_input_bytes == 4_096, "{name}");
        assert!(Host::serves(name));
        assert_eq!(Host::mutates(name), effect == Effect::Write, "{name}");
    }
    // The depth commands precede the agent, gate, toolbox and picture commands.
    let names: Vec<&str> = all.iter().map(|d| d.name).collect();
    let end = names.len() - voxvulgi_walks::AGENT_DESCRIPTORS.len() - voxvulgi_gates::DESCRIPTORS.len()
        - voxvulgi_toolbox::DESCRIPTORS.len() - voxvulgi_pictures::DESCRIPTORS.len();
    assert_eq!(names[end - NEW.len()..end], NEW.map(|(n, _)| n));
    assert_eq!(voxvulgi_walks::DESCRIPTORS.len(), 4);
    let count = |list: &[CommandDescriptor], effect: Effect| list.iter().filter(|d| d.effect == effect).count();
    for profile in [ProfileKind::Installed, ProfileKind::InstalledProof, ProfileKind::Headless] {
        let on = Host::descriptors_for(profile, true);
        assert_eq!((count(&on, Effect::Read), count(&on, Effect::Write)), (42, 50), "{profile:?}");
        let off = Host::descriptors_for(profile, false);
        assert!(off.iter().all(|d| d.effect == Effect::Read) && off.len() == 42, "{profile:?}");
        assert!(!off.iter().any(|d| d.name == "sourcebook.depth.check"), "{profile:?}: the check follows actions_enabled");
    }
    assert_eq!(Host::descriptors_for(ProfileKind::Installed, true).len(), 92);
}

#[test]
fn wp0363_host_wiring_in_source() {
    let src = |name: &str| std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name)).unwrap().replace("\r\n", "\n");
    let registry = src("registry.rs");
    assert!(registry.contains(".chain(voxvulgi_calendar_io::DESCRIPTORS).chain(voxvulgi_walks::DESCRIPTORS)"));
    assert_eq!(registry.matches("starts_with(\"sourcebook.depth.\")").count(), 1, "one dispatch line");
    let schema = src("schema.rs");
    let step = &schema[schema.find("pub fn schema_step_with_report(").unwrap()..];
    let at = |needle: &str| step.find(needle).unwrap_or_else(|| panic!("{needle}"));
    let (calendar, walks) = (at("store.define(voxvulgi_calendar::CALENDAR_SCHEMA)"), at("store.define(voxvulgi_walks::WALK_SCHEMA)"));
    assert!(calendar < walks && walks < at("open_journal(") && walks < at("run_repair("), "WALK_SCHEMA after CALENDAR_SCHEMA, before the journal and the repair");
    assert!(step.contains("walks_index_ms") && step.contains("\"walks_index_ms\": report.walks_index_ms"));
    for statement in voxvulgi_walks::WALK_SCHEMA {
        assert!(voxvulgi_kernel::schema::is_additive(statement) && !statement.to_ascii_uppercase().contains("CONCURRENTLY"), "{statement}");
    }
    assert_eq!(voxvulgi_walks::WALK_SCHEMA.len(), 2);
    assert!(src("lib.rs").contains("\nmod walks;\n"));
    // The engine is named only in the host; voxvulgi_walks names none of it.
    let walks_src = std::fs::read_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../voxvulgi_walks/src")).unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect::<String>();
    assert!(!walks_src.contains("voxvulgi_engine"));
}
