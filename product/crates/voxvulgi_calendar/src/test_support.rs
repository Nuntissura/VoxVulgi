//! In-crate test helpers; the store fake and fixtures live in `tests/support`.

use voxvulgi_annotations::SaveContext;

#[allow(dead_code)]
pub fn ctx(op: &str) -> SaveContext {
    SaveContext {
        save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(),
        op_id: op.into(),
        op_hash: "a".repeat(64),
        actor: "operator".into(),
        actor_verified: true,
        at_ms: 1_796_000_000_000,
    }
}
