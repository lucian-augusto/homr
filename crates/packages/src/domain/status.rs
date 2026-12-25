use homr_kernel::{PackageName, RelPath, text};

use super::{ConflictKind, Observed, Target};

/// One file of a package, as it stands at its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileState {
    Linked,
    Missing,
    /// Something else is there.
    Occupied(Observed),
    /// The way to it is blocked, or it lands in or around the repository:
    /// no flag would let it be linked.
    Blocked(ConflictKind),
}

/// Something in a package's source that homr won't link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The path below the package's source, as found: print it with
    /// [`Skipped::display`].
    pub path: String,
    pub reason: SkipReason,
}

impl Skipped {
    /// The path for the terminal, through `text::plain`.
    pub fn display(&self) -> String {
        text::plain(&self.path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkipReason {
    /// A symbolic link inside the repository: never followed.
    SymlinkInRepo,
    NotUtf8,
    /// Not a file or directory (socket, device, fifo).
    Special,
    /// The walk hit its limit on files or depth.
    TooMany,
    /// Named in `files`, but not there.
    NotFound,
    /// A user's file left by an adoption that stopped halfway
    /// (`.<name>.homr-adopt`): never one of the package's, but shown, as
    /// it may be the only copy of the user's version.
    HalfAdopted,
}

impl SkipReason {
    pub fn describe(self) -> &'static str {
        match self {
            Self::SymlinkInRepo => "a symbolic link inside the repository (not followed)",
            Self::NotUtf8 => "its name isn't UTF-8",
            Self::Special => "not a regular file or directory",
            Self::TooMany => "past the limit of files or depth",
            Self::NotFound => "listed in homr.toml but not in the repository",
            Self::HalfAdopted => {
                "left by an adoption that stopped halfway: it may be your only copy of that file"
            }
        }
    }
}

/// A package and each of its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageStatus {
    pub name: PackageName,
    pub target: Target,
    pub active: bool,
    /// `false` when the manifest limits the package to other systems.
    pub for_this_os: bool,
    pub files: Vec<(RelPath, FileState)>,
    pub skipped: Vec<Skipped>,
}

/// A package at a glance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Summary {
    Empty,
    Linked,
    Partial { linked: usize, total: usize },
    NotLinked,
    Conflicts(usize),
}

impl PackageStatus {
    pub fn summary(&self) -> Summary {
        let total = self.files.len();
        let linked = self
            .files
            .iter()
            .filter(|(_, s)| *s == FileState::Linked)
            .count();
        let occupied = self
            .files
            .iter()
            .filter(|(_, s)| matches!(s, FileState::Occupied(_) | FileState::Blocked(_)))
            .count();
        match (total, linked, occupied) {
            (0, _, _) => Summary::Empty,
            (_, _, n) if n > 0 => Summary::Conflicts(n),
            (t, l, _) if l == t => Summary::Linked,
            (_, 0, _) => Summary::NotLinked,
            (t, l, _) => Summary::Partial {
                linked: l,
                total: t,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(states: Vec<FileState>) -> PackageStatus {
        PackageStatus {
            name: PackageName::new("x").unwrap(),
            target: Target::home(),
            active: false,
            for_this_os: true,
            files: states
                .into_iter()
                .enumerate()
                .map(|(i, s)| (RelPath::new(&format!("f{i}")).unwrap(), s))
                .collect(),
            skipped: vec![],
        }
    }

    #[test]
    fn summaries() {
        use FileState::*;
        assert_eq!(status(vec![]).summary(), Summary::Empty);
        assert_eq!(status(vec![Linked, Linked]).summary(), Summary::Linked);
        assert_eq!(status(vec![Missing, Missing]).summary(), Summary::NotLinked);
        assert_eq!(
            status(vec![Linked, Missing, Missing]).summary(),
            Summary::Partial {
                linked: 1,
                total: 3
            }
        );
        // Any conflict outweighs the rest.
        assert_eq!(
            status(vec![Linked, Occupied(Observed::File), Missing]).summary(),
            Summary::Conflicts(1)
        );
        assert_eq!(
            status(vec![Blocked(ConflictKind::InsideRepo), Missing]).summary(),
            Summary::Conflicts(1)
        );
    }

    #[test]
    fn a_skipped_path_prints_filtered() {
        let s = Skipped {
            path: "a\x1b[2Jb\u{202e}".into(),
            reason: SkipReason::SymlinkInRepo,
        };
        assert_eq!(s.display(), "a[2Jb");
    }
}
