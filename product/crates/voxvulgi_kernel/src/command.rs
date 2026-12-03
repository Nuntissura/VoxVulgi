//! Command descriptors of the one Sourcebook registry (decision registry).

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Read,
    Write,
    Proof,
}

impl Effect {
    /// Write and proof commands follow `actions_enabled`.
    pub fn mutates(self) -> bool {
        matches!(self, Effect::Write | Effect::Proof)
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct CommandDescriptor {
    pub name: &'static str,
    pub effect: Effect,
    pub max_input_bytes: usize,
    pub summary: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0359_command_descriptor_serialises() {
        let descriptor = CommandDescriptor {
            name: "sourcebook.note.set",
            effect: Effect::Write,
            max_input_bytes: 131_072,
            summary: "Save the note of one item.",
        };
        assert_eq!(
            serde_json::to_value(descriptor).unwrap(),
            serde_json::json!({"name": "sourcebook.note.set", "effect": "write", "max_input_bytes": 131072, "summary": "Save the note of one item."})
        );
        assert!(Effect::Write.mutates() && Effect::Proof.mutates() && !Effect::Read.mutates());
    }
}
