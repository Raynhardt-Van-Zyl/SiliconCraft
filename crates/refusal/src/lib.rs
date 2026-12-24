//! The typed refusal every SiliconCraft crate returns when it cannot do what was asked.
//!
//! - Design: DESIGN_SPEC.md §3, principle 11 ("Transparent limitations"): unsupported
//!   functionality never silently produces an apparently valid result.
//! - Milestone: M0
//!
//! While SiliconCraft is an architectural skeleton, every stub returns
//! [`Refusal::NotImplemented`] naming itself and its spec section. A stub never panics, so the
//! CLI, the MCP server and the app can report it like any other refusal. `todo!()` and
//! `unimplemented!()` are denied by the workspace lints for that reason.

use std::fmt;

/// Every SiliconCraft crate's result type until it grows a richer error of its own.
pub type Result<T> = std::result::Result<T, Refusal>;

/// Why an operation did not produce a result.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// Designed but not written yet: a place for a contributor to start.
    NotImplemented {
        /// The function, as `crate::Type::function`.
        what: &'static str,
        /// The DESIGN_SPEC.md section that describes it.
        spec: &'static str,
    },
    /// Implemented, but this input is outside what it supports, and it says why.
    Unsupported {
        /// The operation that refused.
        what: &'static str,
        /// What is unsupported about this input.
        reason: String,
    },
    /// The input breaks the operation's contract, such as an inverted rectangle or a zero grid.
    Invalid {
        /// The operation that refused.
        what: &'static str,
        /// Which rule the input breaks.
        reason: String,
    },
    /// The design changed since the request was written: read it again and retry (concurrent
    /// modification detection, DESIGN_SPEC.md §14.2).
    Conflict {
        /// The operation that refused.
        what: &'static str,
        /// What changed.
        reason: String,
    },
    /// Reading or writing a file failed: the operation did nothing it could not undo, unless the reason says what it did.
    Io {
        /// The operation that refused.
        what: &'static str,
        /// The file and the operating system's error.
        reason: String,
    },
    /// An external program failed, was stopped, or gave a result that cannot be trusted
    /// (DESIGN_SPEC.md §15).
    Tool {
        /// The operation that refused.
        what: &'static str,
        /// What the program did, with the lines of its log that say why.
        reason: String,
    },
    /// The exact integer result would not fit: SiliconCraft refuses rather than wrap or round.
    Overflow {
        /// The operation that refused.
        what: &'static str,
    },
}

impl Refusal {
    /// A designed operation that nobody has implemented yet.
    pub const fn not_implemented(what: &'static str, spec: &'static str) -> Self {
        Self::NotImplemented { what, spec }
    }

    /// An implemented operation refusing an input it does not support.
    pub fn unsupported(what: &'static str, reason: impl Into<String>) -> Self {
        Self::Unsupported { what, reason: reason.into() }
    }

    /// An operation refusing input that breaks its contract.
    pub fn invalid(what: &'static str, reason: impl Into<String>) -> Self {
        Self::Invalid { what, reason: reason.into() }
    }

    /// An operation refusing a request written against an older state of the design.
    pub fn conflict(what: &'static str, reason: impl Into<String>) -> Self {
        Self::Conflict { what, reason: reason.into() }
    }

    /// An operation that could not read or write a file.
    pub fn io(what: &'static str, reason: impl Into<String>) -> Self {
        Self::Io { what, reason: reason.into() }
    }

    /// An operation that got no usable result from an external program.
    pub fn tool(what: &'static str, reason: impl Into<String>) -> Self {
        Self::Tool { what, reason: reason.into() }
    }

    /// An operation whose exact integer result would overflow.
    pub const fn overflow(what: &'static str) -> Self {
        Self::Overflow { what }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotImplemented { what, spec } => {
                write!(f, "{what} is not implemented yet (DESIGN_SPEC.md {spec}); contributions welcome")
            }
            Self::Unsupported { what, reason } => write!(f, "{what} does not support this: {reason}"),
            Self::Invalid { what, reason } => write!(f, "{what} refused invalid input: {reason}"),
            Self::Conflict { what, reason } => write!(f, "{what} refused a stale request: {reason}"),
            Self::Io { what, reason } => write!(f, "{what} could not read or write a file: {reason}"),
            Self::Tool { what, reason } => write!(f, "{what} got no usable result: {reason}"),
            Self::Overflow { what } => write!(f, "{what} would overflow exact integer arithmetic"),
        }
    }
}

impl std::error::Error for Refusal {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every refusal names the operation, so a CLI or MCP client can show them as they are.
    #[test]
    fn refusals_say_what_refused_and_why() {
        let stub = Refusal::not_implemented("geometry::union", "§7.2");
        assert_eq!(stub.to_string(), "geometry::union is not implemented yet (DESIGN_SPEC.md §7.2); contributions welcome");
        let unsupported = Refusal::unsupported("geometry::union", "any-angle polygons");
        assert_eq!(unsupported.to_string(), "geometry::union does not support this: any-angle polygons");
        let invalid = Refusal::invalid("geometry::snap_to_grid", "the grid must be positive");
        assert_eq!(invalid.to_string(), "geometry::snap_to_grid refused invalid input: the grid must be positive");
        let conflict = Refusal::conflict("commands::History::commit", "the design is at revision 4, not 3");
        assert_eq!(conflict.to_string(), "commands::History::commit refused a stale request: the design is at revision 4, not 3");
        assert_eq!(
            Refusal::io("storage::load", "project.toml: not found").to_string(),
            "storage::load could not read or write a file: project.toml: not found"
        );
        let tool = Refusal::tool("adapters::run_ngspice", "ngspice exited with code 1");
        assert_eq!(tool.to_string(), "adapters::run_ngspice got no usable result: ngspice exited with code 1");
        assert_eq!(Refusal::overflow("geometry::Rect::area").to_string(), "geometry::Rect::area would overflow exact integer arithmetic");
    }
}
