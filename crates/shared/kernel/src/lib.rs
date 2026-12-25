//! Value objects every homr crate agrees on, each checked when built, and the
//! filter for text homr didn't write. No I/O.

mod names;
mod rel_path;
pub mod text;

pub use names::{PackageName, ProfileName};
pub use rel_path::RelPath;

/// Why a value object couldn't be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KernelError {
    #[error("{kind} {value:?} is not valid: {reason}")]
    Invalid {
        kind: &'static str,
        /// The value as given, filtered for printing.
        value: String,
        reason: &'static str,
    },
}

impl KernelError {
    pub(crate) fn invalid(kind: &'static str, value: &str, reason: &'static str) -> Self {
        Self::Invalid {
            kind,
            value: text::plain(value),
            reason,
        }
    }
}
