//! [`PackageSource`] on the repository's folder.

use std::collections::HashMap;
use std::fs::{self, FileType};
use std::path::{Path, PathBuf};

use homr_kernel::RelPath;

use super::home_fs::ADOPTING;
use super::{MAX_DEPTH, MAX_FILES, manifest_dto, read_capped};
use crate::domain::{
    Entry, Listing, Manifest, ManifestError, PackageSpec, PackagesError, SkipReason, Skipped,
};
use crate::port::outbound::PackageSource;

/// The dotfiles repository, read only.
#[derive(Debug, Clone)]
pub struct RepoSource {
    root: PathBuf,
    /// Entries a package's walk reads before it stops.
    limit: usize,
}

impl RepoSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            limit: MAX_FILES,
        }
    }

    #[cfg(test)]
    fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
}

/// What a name found among a directory's entries is.
enum Found {
    Dir(PathBuf),
    File,
    Link,
    Special,
    Missing,
    /// The walk's budget ran out before the name was found.
    Stopped,
}

/// Entries read so far, against a limit: the walk's listings and the
/// lookups of names alike. A folder looked in is read once, and its names
/// kept for the next lookup there (`None`: the folder isn't there).
#[derive(Debug)]
struct Budget {
    read: usize,
    limit: usize,
    names: HashMap<PathBuf, Option<HashMap<String, FileType>>>,
}

impl Budget {
    fn new(limit: usize) -> Self {
        Self {
            read: 0,
            limit,
            names: HashMap::new(),
        }
    }

    fn unlimited() -> Self {
        Self::new(usize::MAX)
    }

    /// One more entry read; false once past the limit.
    fn take(&mut self) -> bool {
        self.read = self.read.saturating_add(1);
        self.read <= self.limit
    }
}

/// What a lookup of one name in a folder saw.
enum Seen {
    Is(FileType),
    Missing,
    Stopped,
}

/// Find `rel` below `base` one part at a time, each by its exact name
/// among the directory's entries, never by opening the path: on a
/// case-insensitive disk, `Kitty` (or an accent written the other way)
/// would open another name. A link is reported, never gone through.
/// Every entry read counts against `budget`.
fn find_exact(base: &Path, rel: &RelPath, budget: &mut Budget) -> Result<Found, PackagesError> {
    let mut dir = base.to_path_buf();
    let parts: Vec<&str> = rel.parts().collect();
    for (i, part) in parts.iter().enumerate() {
        let kind = match entry_type(&dir, part, budget)? {
            Seen::Is(kind) => kind,
            Seen::Missing => return Ok(Found::Missing),
            Seen::Stopped => return Ok(Found::Stopped),
        };
        let last = i + 1 == parts.len();
        dir.push(part);
        if kind.is_symlink() {
            return Ok(Found::Link);
        }
        if kind.is_dir() {
            continue;
        }
        if !last {
            return Ok(Found::Missing);
        }
        return Ok(if kind.is_file() {
            Found::File
        } else {
            Found::Special
        });
    }
    Ok(Found::Dir(dir))
}

/// The type of the entry named exactly `name` in `dir`, without following
/// it; missing if there is none (or `dir` isn't there). `dir` is read the
/// first time only.
fn entry_type(dir: &Path, name: &str, budget: &mut Budget) -> Result<Seen, PackagesError> {
    if !budget.names.contains_key(dir) {
        let Some(names) = read_names(dir, budget)? else {
            return Ok(Seen::Stopped);
        };
        budget.names.insert(dir.to_path_buf(), names);
    }
    Ok(
        match budget.names[dir].as_ref().and_then(|names| names.get(name)) {
            Some(kind) => Seen::Is(*kind),
            None => Seen::Missing,
        },
    )
}

/// Every name in `dir` with its type (a name that isn't UTF-8 can't be
/// looked up, so it is left out); `Some(None)` if `dir` isn't there, and
/// `None` if the budget ran out.
fn read_names(
    dir: &Path,
    budget: &mut Budget,
) -> Result<Option<Option<HashMap<String, FileType>>>, PackagesError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Some(None)),
        Err(e) => return Err(PackagesError::io("listing", dir, e)),
    };
    let mut names = HashMap::new();
    for entry in entries {
        if !budget.take() {
            return Ok(None);
        }
        let entry = entry.map_err(|e| PackagesError::io("listing", dir, e))?;
        if let Some(name) = entry.file_name().to_str() {
            let kind = entry
                .file_type()
                .map_err(|e| PackagesError::io("reading", &entry.path(), e))?;
            names.insert(name.to_owned(), kind);
        }
    }
    Ok(Some(Some(names)))
}

/// A file left by an adoption that stopped halfway (`.<name>.homr-adopt`):
/// never one of the package's, but shown, as it may be the user's only
/// copy. Adoption moves only regular files, so nothing else is one.
fn is_leftover(name: &str, is_file: bool) -> bool {
    is_file && name.starts_with('.') && name.ends_with(ADOPTING)
}

/// How a skipped folder is shown: its path below the source, or `.` for
/// the source itself.
fn shown_dir(rel: Option<&RelPath>) -> String {
    rel.map_or_else(|| ".".to_owned(), |r| r.as_str().to_owned())
}

/// A walk below a package's source, bounded by the entries it reads (of
/// every kind, the lookups of `files` names included), not only the files
/// it keeps.
struct Walk<'a> {
    spec: &'a PackageSpec,
    listing: Listing,
    budget: Budget,
    stopped: bool,
}

impl Walk<'_> {
    fn skip(&mut self, path: String, reason: SkipReason) {
        self.listing.skipped.push(Skipped { path, reason });
    }

    /// Report `.<name>.homr-adopt` beside the named `file`, if it is there.
    fn half_adopted(&mut self, source: &Path, file: &RelPath) -> Result<(), PackagesError> {
        let name = format!(".{}{ADOPTING}", file.file_name());
        let leftover = match file.parent() {
            Some(parent) => parent.child(&name),
            None => RelPath::new(&name),
        };
        let Ok(leftover) = leftover else {
            return Ok(());
        };
        // Adoption only ever moves a regular file: anything else, a link on
        // the way included, is no leftover.
        match find_exact(source, &leftover, &mut self.budget)? {
            Found::File if is_leftover(leftover.file_name(), true) => {
                self.skip(leftover.as_str().to_owned(), SkipReason::HalfAdopted)
            }
            Found::Stopped => self.stop(leftover.as_str().to_owned()),
            _ => {}
        }
        Ok(())
    }

    /// The budget ran out at `path`: said once, and nothing more is read.
    fn stop(&mut self, path: String) {
        self.stopped = true;
        self.skip(path, SkipReason::TooMany);
    }

    /// Everything below `dir`, whose path below the source is `rel`.
    fn dir(
        &mut self,
        dir: &Path,
        rel: Option<&RelPath>,
        depth: usize,
    ) -> Result<(), PackagesError> {
        let shown = |name: &str| match rel {
            Some(rel) => format!("{}/{name}", rel.as_str()),
            None => name.to_owned(),
        };
        if depth > MAX_DEPTH {
            self.skip(shown_dir(rel), SkipReason::TooMany);
            return Ok(());
        }
        if self.stopped {
            return Ok(());
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(dir).map_err(|e| PackagesError::io("listing", dir, e))? {
            if !self.budget.take() {
                self.stop(shown_dir(rel));
                break;
            }
            entries.push(entry.map_err(|e| PackagesError::io("listing", dir, e))?);
        }
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if self.stopped {
                return Ok(());
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                self.skip(
                    shown(&entry.file_name().to_string_lossy()),
                    SkipReason::NotUtf8,
                );
                continue;
            };
            // Ignored names, `.git` above all, aren't even walked.
            if self.spec.ignores(&name) {
                continue;
            }
            let kind = entry
                .file_type()
                .map_err(|e| PackagesError::io("reading", &entry.path(), e))?;
            if is_leftover(&name, kind.is_file()) {
                self.skip(shown(&name), SkipReason::HalfAdopted);
                continue;
            }
            let child = match rel {
                Some(rel) => rel.child(&name),
                None => RelPath::new(&name),
            };
            let Ok(child) = child else {
                self.skip(shown(&name), SkipReason::NotUtf8);
                continue;
            };
            if kind.is_symlink() {
                self.skip(child.as_str().to_owned(), SkipReason::SymlinkInRepo);
            } else if kind.is_dir() {
                self.dir(&entry.path(), Some(&child), depth + 1)?;
            } else if kind.is_file() {
                self.listing.files.push(child);
            } else {
                self.skip(child.as_str().to_owned(), SkipReason::Special);
            }
        }
        Ok(())
    }
}

impl PackageSource for RepoSource {
    fn manifest(&self) -> Result<Manifest, PackagesError> {
        let path = self.root.join("homr.toml");
        let text = read_capped(&path, |why| ManifestError(why).into())?;
        match text {
            None => Ok(Manifest::default()),
            Some(text) => Ok(manifest_dto::parse(&text)?),
        }
    }

    fn entries(&self, dir: Option<&RelPath>) -> Result<Vec<Entry>, PackagesError> {
        let path = match dir {
            None => self.root.clone(),
            Some(rel) => match find_exact(&self.root, rel, &mut Budget::unlimited())? {
                Found::Dir(path) => path,
                _ => return Ok(Vec::new()),
            },
        };
        let mut out = Vec::new();
        for entry in fs::read_dir(&path).map_err(|e| PackagesError::io("listing", &path, e))? {
            let entry = entry.map_err(|e| PackagesError::io("listing", &path, e))?;
            // A name that isn't UTF-8 can't be written in the manifest.
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let kind = entry
                .file_type()
                .map_err(|e| PackagesError::io("reading", &entry.path(), e))?;
            out.push(Entry {
                name,
                is_dir: kind.is_dir(),
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn files(&self, spec: &PackageSpec) -> Result<Listing, PackagesError> {
        let mut walk = Walk {
            spec,
            listing: Listing::default(),
            budget: Budget::new(self.limit),
            stopped: false,
        };
        let source = match &spec.source {
            None => self.root.clone(),
            Some(source) => match find_exact(&self.root, source, &mut walk.budget)? {
                Found::Dir(path) => path,
                found => {
                    let reason = match found {
                        Found::Link => SkipReason::SymlinkInRepo,
                        Found::File | Found::Special => SkipReason::Special,
                        Found::Stopped => SkipReason::TooMany,
                        _ => SkipReason::NotFound,
                    };
                    walk.skip(source.as_str().to_owned(), reason);
                    return Ok(walk.listing);
                }
            },
        };
        match &spec.files {
            None => walk.dir(&source, None, 0)?,
            Some(named) => {
                // An entry named twice is walked once.
                let named: std::collections::BTreeSet<&RelPath> = named.iter().collect();
                for file in named {
                    if walk.stopped {
                        break;
                    }
                    let found = find_exact(&source, file, &mut walk.budget)?;
                    let named_file = !matches!(found, Found::Dir(_) | Found::Stopped);
                    match found {
                        Found::Dir(path) => walk.dir(&path, Some(file), file.parts().count())?,
                        Found::File if is_leftover(file.file_name(), true) => {
                            walk.skip(file.as_str().to_owned(), SkipReason::HalfAdopted)
                        }
                        Found::File => walk.listing.files.push((*file).clone()),
                        Found::Link => {
                            walk.skip(file.as_str().to_owned(), SkipReason::SymlinkInRepo)
                        }
                        Found::Special => walk.skip(file.as_str().to_owned(), SkipReason::Special),
                        Found::Missing => walk.skip(file.as_str().to_owned(), SkipReason::NotFound),
                        Found::Stopped => walk.stop(file.as_str().to_owned()),
                    }
                    // A file named, there or not, may have a leftover from an
                    // adoption that stopped halfway beside it: the walk below
                    // a folder sees those, a named file is never walked.
                    if named_file {
                        walk.half_adopted(&source, file)?;
                    }
                }
            }
        }
        walk.listing.files.sort();
        walk.listing.files.dedup();
        // Overlapping entries (`lua` and `lua/x`) see one thing twice.
        let mut seen = std::collections::HashSet::new();
        walk.listing
            .skipped
            .retain(|s| seen.insert((s.path.clone(), s.reason)));
        Ok(walk.listing)
    }
}

#[cfg(test)]
mod tests;
