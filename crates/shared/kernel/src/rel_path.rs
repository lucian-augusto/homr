//! A relative path that can't climb out of the directory it is joined to.

use std::path::{Component, Path, PathBuf};

use crate::{KernelError, text};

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

    /// `self` followed by `other`. Checked again: both parts are plain, but
    /// together they may be longer than a path may be.
    pub fn join(&self, other: &RelPath) -> Result<RelPath, KernelError> {
        Self::new(&format!("{}/{}", self.0, other.0))
    }

    /// The path exactly as built: for joining and comparing, never for
    /// printing (it may hold control or bidi characters; see [`display`]).
    ///
    /// [`display`]: RelPath::display
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path for the terminal, through [`text::plain`]: control, bidi,
    /// zero-width and tag characters dropped. Not the path itself, so it is
    /// never parsed back or used to reach a file. There is no `Display`, so
    /// `to_string()` can't stand in for either.
    pub fn display(&self) -> String {
        text::plain(&self.0)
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
        assert_eq!(p.join(&q).unwrap().as_str(), "a/b/c/x/y");
        assert_eq!(p.child("d").unwrap().as_str(), "a/b/c/d");
        assert!(p.child("..").is_err());
        assert!(p.child("d/e").is_err());
        assert_eq!(p.to_path_buf(), PathBuf::from("a").join("b").join("c"));
    }

    #[test]
    fn join_refuses_a_path_past_the_length_limit() {
        let half = RelPath::new(&"a".repeat(MAX_LEN / 2)).unwrap();
        assert!(
            half.join(&half)
                .unwrap_err()
                .to_string()
                .contains("too long")
        );
        let longest = RelPath::new(&"a".repeat(MAX_LEN)).unwrap();
        assert!(longest.join(&RelPath::new("b").unwrap()).is_err());
    }

    #[test]
    fn display_filters_but_as_str_keeps_the_path_exact() {
        let raw = "conf/a\x1b[31mb\u{202e}c";
        let p = RelPath::new(raw).unwrap();
        assert_eq!(p.as_str(), raw);
        assert_eq!(p.display(), "conf/a[31mbc");
    }
}
