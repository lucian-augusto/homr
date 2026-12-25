//! A relative path that can't climb out of the directory it is joined to.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::KernelError;

const KIND: &str = "relative path";
const MAX_LEN: usize = 4096;

/// A non-empty relative path of plain parts: no root, no prefix, no `.`, no
/// `..`, no empty part, no NUL, valid UTF-8. Joining it to a directory
/// always stays inside that directory (as far as the path's text goes:
/// links on the way are the file system adapter's business).
///
/// Written with `/` whatever the platform.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RelPath(String);

impl RelPath {
    pub fn new(value: &str) -> Result<Self, KernelError> {
        let invalid = |reason| Err(KernelError::invalid(KIND, value, reason));
        if value.is_empty() {
            return invalid("it is empty");
        }
        if value.len() > MAX_LEN {
            return invalid("it is too long");
        }
        if value.contains('\0') {
            return invalid("it contains a NUL character");
        }
        if value.contains('\\') {
            return invalid("it contains a backslash");
        }
        if value.starts_with('/') {
            return invalid("it is absolute");
        }
        for part in value.split('/') {
            match part {
                "" => return invalid("it has an empty part"),
                "." | ".." => return invalid("it has a '.' or '..' part"),
                _ => {}
            }
        }
        // Belt and braces: what std makes of it must be plain parts too
        // (catches Windows prefixes such as `C:`).
        if !Path::new(value)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            return invalid("it is not a plain relative path");
        }
        Ok(Self(value.to_owned()))
    }

    /// One more part below this path; the part must be a single plain name.
    pub fn child(&self, name: &str) -> Result<Self, KernelError> {
        if name.contains('/') {
            return Err(KernelError::invalid(KIND, name, "it is not a single name"));
        }
        Self::new(&format!("{}/{name}", self.0))
    }

    /// `self` followed by `other`.
    pub fn join(&self, other: &RelPath) -> RelPath {
        // Both are valid, so their concatenation is.
        RelPath(format!("{}/{}", self.0, other.0))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path for the platform, to join to a base directory.
    pub fn to_path_buf(&self) -> PathBuf {
        self.0.split('/').collect()
    }

    /// The parts, top first.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }

    /// The last part.
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// The path without its last part; `None` for a single part.
    pub fn parent(&self) -> Option<RelPath> {
        self.0
            .rsplit_once('/')
            .map(|(head, _)| RelPath(head.to_owned()))
    }
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::str::FromStr for RelPath {
    type Err = KernelError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_relative_paths() {
        for p in [".config", ".config/nvim", "a/b/c.lua", "..hidden", "a..b"] {
            assert_eq!(RelPath::new(p).unwrap().as_str(), p);
        }
    }

    #[test]
    fn refuses_paths_that_climb_out() {
        for p in [
            "", "/etc", "..", "../x", "a/../b", "a/./b", ".", "a//b", "a/", "a\\..\\b", "a\0b",
            "C:\\x",
        ] {
            assert!(RelPath::new(p).is_err(), "{p:?} accepted");
        }
    }

    #[test]
    fn parts_parent_and_join() {
        let p = RelPath::new("a/b/c").unwrap();
        assert_eq!(p.parts().collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(p.file_name(), "c");
        assert_eq!(p.parent().unwrap().as_str(), "a/b");
        assert_eq!(RelPath::new("a").unwrap().parent(), None);
        let q = RelPath::new("x/y").unwrap();
        assert_eq!(p.join(&q).as_str(), "a/b/c/x/y");
        assert_eq!(p.child("d").unwrap().as_str(), "a/b/c/d");
        assert!(p.child("..").is_err());
        assert!(p.child("d/e").is_err());
        assert_eq!(p.to_path_buf(), PathBuf::from("a").join("b").join("c"));
    }
}
