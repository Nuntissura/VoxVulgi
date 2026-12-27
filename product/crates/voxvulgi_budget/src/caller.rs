//! Who calls a toolbox command (VV-0373-TD-006): the operator's own window, a verified seat, or a
//! bridge-token caller under the name it declared itself.

use voxvulgi_kernel::SbError;

/// A verified seat may not carry the operator's name.
pub const BAD_AGENT_NAME: &str = "An agent cannot be named operator.";
/// A name a bridge-token caller gets when it declares none (or the operator's).
pub const UNNAMED: &str = "unnamed";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// `operator` for the window, the seat's name, or the declared name (never the operator's).
    pub added_by: String,
    /// True for the window and a verified seat; false for a declared name.
    pub verified: bool,
    /// The operator's own window: via `operator`, not metered.
    pub window: bool,
}

impl Caller {
    /// The caller of a request: `window` for the operator's own window; else `actor` is a seat's
    /// name when `verified`, or what a bridge-token caller declared (blank and `operator` read as
    /// [`UNNAMED`], so a declared name is never the operator's). A verified seat named `operator`
    /// (any case) is refused with [`BAD_AGENT_NAME`]: only the window is the operator.
    pub fn of(actor: &str, verified: bool, window: bool) -> Result<Caller, SbError> {
        let name = actor.trim();
        let operator = name.eq_ignore_ascii_case("operator");
        if window {
            Ok(Caller { added_by: "operator".into(), verified: true, window })
        } else if verified && operator {
            Err(SbError::invalid_input(BAD_AGENT_NAME))
        } else if verified {
            Ok(Caller { added_by: name.to_owned(), verified, window })
        } else {
            let declared = if name.is_empty() || operator { UNNAMED } else { name };
            Ok(Caller { added_by: declared.to_owned(), verified, window })
        }
    }

    /// `operator` for the window, `agent` for every bridge caller.
    pub fn via(&self) -> &'static str {
        if self.window { "operator" } else { "agent" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxvulgi_kernel::ErrorCode;

    #[test]
    fn wp0373_callers() {
        assert_eq!(Caller::of("operator", true, true).unwrap(), Caller { added_by: "operator".into(), verified: true, window: true });
        assert_eq!(Caller::of("seat-1", true, false).unwrap(), Caller { added_by: "seat-1".into(), verified: true, window: false });
        assert_eq!(Caller::of(" codex.agent-1 ", false, false).unwrap(), Caller { added_by: "codex.agent-1".into(), verified: false, window: false });
        // the window is the operator whatever name the request carries
        assert_eq!(Caller::of("someone", false, true).unwrap(), Caller { added_by: "operator".into(), verified: true, window: true });
        assert_eq!((Caller::of("operator", true, true).unwrap().via(), Caller::of("seat-1", true, false).unwrap().via()), ("operator", "agent"));
        // a declared name is never the operator's, and never blank
        for declared in ["operator", " Operator ", "OPERATOR", "", "  "] {
            assert_eq!(Caller::of(declared, false, false).unwrap(), Caller { added_by: "unnamed".into(), verified: false, window: false }, "{declared:?}");
        }
        // a verified seat is never named operator: only the window is the operator
        for name in ["operator", " Operator ", "OPERATOR"] {
            let refused = Caller::of(name, true, false).unwrap_err();
            assert_eq!((refused.code, refused.message.as_str()), (ErrorCode::InvalidInput, "An agent cannot be named operator."), "{name:?}");
        }
        assert_eq!(Caller::of("operator-2", true, false).unwrap().added_by, "operator-2");
    }
}
