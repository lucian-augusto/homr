//! Name patterns for `ignore`: `*` (any run of characters) and `?` (one
//! character), matched against a single file or directory name.

use homr_kernel::text;

/// A pattern from the manifest. Its text is the repository's, so it has no
/// `Display`: [`Glob::display`] is for the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glob(String);

impl Glob {
    /// A pattern for one name: no `/`, not empty.
    pub fn new(pattern: &str) -> Option<Self> {
        (!pattern.is_empty() && !pattern.contains('/') && !pattern.contains('\0'))
            .then(|| Self(pattern.to_owned()))
    }

    pub fn matches(&self, name: &str) -> bool {
        let pattern: Vec<char> = self.0.chars().collect();
        let name: Vec<char> = name.chars().collect();
        // Classic two-pointer wildcard match with backtracking to the last `*`.
        // A `*` in the pattern is always a wildcard, so it is tested first:
        // a name may hold a `*` of its own, which it must not be matched as.
        let (mut p, mut n) = (0, 0);
        let mut star: Option<(usize, usize)> = None;
        while n < name.len() {
            if p < pattern.len() && pattern[p] == '*' {
                star = Some((p, n));
                p += 1;
            } else if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
                p += 1;
                n += 1;
            } else if let Some((sp, sn)) = star {
                p = sp + 1;
                n = sn + 1;
                star = Some((sp, sn + 1));
            } else {
                return false;
            }
        }
        pattern[p..].iter().all(|&c| c == '*')
    }
}

impl Glob {
    /// The pattern for the terminal, through `text::plain`.
    pub fn display(&self) -> String {
        text::plain(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_filters_the_pattern() {
        assert_eq!(Glob::new("*.l\u{202e}og\x1b").unwrap().display(), "*.log");
    }

    fn m(p: &str, n: &str) -> bool {
        Glob::new(p).unwrap().matches(n)
    }

    #[test]
    fn wildcards() {
        assert!(m("*.log", "a.log"));
        assert!(m("*.log", ".log"));
        assert!(!m("*.log", "a.log.1"));
        assert!(m("lazy-lock.json", "lazy-lock.json"));
        assert!(m("a?c", "abc"));
        assert!(!m("a?c", "ac"));
        assert!(m("*a*b*", "xxaxxbxx"));
        assert!(m("*", ""));
        assert!(!m("abc", "abcd"));
        // Names may hold a `*` of their own; the pattern's is still a wildcard.
        assert!(m("*", "*abc"));
        assert!(m("*.log", "*x.log"));
        assert!(m("a*", "a*"));
        assert!(m("*b", "**b"));
        assert!(!m("*.log", "*x.txt"));
        assert!(Glob::new("a/b").is_none());
        assert!(Glob::new("").is_none());
        assert!(Glob::new("a\0b").is_none());
    }
}
