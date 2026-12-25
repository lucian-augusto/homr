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
        /// The value as given, filtered for printing and cut to
        /// [`KernelError::SHOWN`] characters.
        value: String,
        reason: &'static str,
    },
}

impl KernelError {
    /// How much of a rejected value an error keeps: enough to recognise it,
    /// not a copy of whatever was given (a path may be kilobytes long).
    pub const SHOWN: usize = 80;

    pub(crate) fn invalid(kind: &'static str, value: &str, reason: &'static str) -> Self {
        let mut shown: String = text::visible(value).take(Self::SHOWN + 1).collect();
        if shown.chars().count() > Self::SHOWN {
            shown = shown.chars().take(Self::SHOWN).collect();
            shown.push('…');
        }
        Self::Invalid {
            kind,
            value: shown,
            reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejected_value_is_filtered_and_cut() {
        let long = format!("\x1b{}", "x".repeat(5000));
        let KernelError::Invalid { value, .. } = KernelError::invalid("path", &long, "no");
        assert_eq!(value.chars().count(), KernelError::SHOWN + 1);
        assert!(value.ends_with('…') && !value.contains('\x1b'));

        let KernelError::Invalid { value, .. } = KernelError::invalid("path", "short", "no");
        assert_eq!(value, "short");
    }
}
