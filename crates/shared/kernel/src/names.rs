//! Names that come from a repository or the command line: package and
//! profile names. Both end up in paths and on the terminal, so they are kept
//! to a small, printable alphabet.

use std::fmt;

use crate::KernelError;

const MAX_LEN: usize = 64;

/// Letters, digits, `.`, `_`, `-`; 1 to 64 of them; not starting with `.`
/// (hidden directories such as `.git` are never packages) or `-` (it could
/// pass for an option); never `.` or `..`.
fn check(kind: &'static str, value: &str) -> Result<(), KernelError> {
    let invalid = |reason| Err(KernelError::invalid(kind, value, reason));
    if value.is_empty() {
        return invalid("it is empty");
    }
    if value.starts_with('.') || value.starts_with('-') {
        return invalid("it starts with '.' or '-'");
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return invalid("only letters, digits, '.', '_' and '-' are allowed");
    }
    // All ASCII by now, so its length in bytes is its length in characters.
    if value.len() > MAX_LEN {
        return invalid("it is longer than 64 characters");
    }
    Ok(())
}

macro_rules! name_type {
    ($(#[$doc:meta])* $name:ident, $kind:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: &str) -> Result<Self, KernelError> {
                check($kind, value)?;
                Ok(Self(value.to_owned()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = KernelError;
            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl std::str::FromStr for $name {
            type Err = KernelError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }
    };
}

name_type!(
    /// A package: a top-level directory of the repository.
    PackageName,
    "package name"
);
name_type!(
    /// A profile from the manifest: a named set of packages.
    ProfileName,
    "profile name"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ordinary_names() {
        for name in ["nvim", "zsh", "git-config", "kitty_2", "a.b", "X"] {
            assert_eq!(PackageName::new(name).unwrap().as_str(), name);
        }
    }

    #[test]
    fn refuses_names_that_could_escape_or_mislead() {
        for name in [
            "",
            ".",
            "..",
            ".git",
            "-rf",
            "a/b",
            "a\\b",
            "a b",
            "a\u{202e}b",
            "a\x1bb",
            "naïve",
        ] {
            assert!(PackageName::new(name).is_err(), "{name:?} accepted");
        }
        assert!(PackageName::new(&"a".repeat(65)).is_err());
        assert!(PackageName::new(&"a".repeat(64)).is_ok());
    }

    #[test]
    fn a_short_name_of_wide_characters_is_refused_for_its_alphabet_not_its_length() {
        let err = PackageName::new(&"é".repeat(40)).unwrap_err().to_string();
        assert!(err.contains("only letters"), "{err}");
    }

    #[test]
    fn error_text_is_filtered() {
        let err = ProfileName::new("w\x1b[31mork").unwrap_err().to_string();
        assert!(!err.contains('\x1b'), "{err}");
    }
}
