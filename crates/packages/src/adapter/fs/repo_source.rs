//! [`PackageSource`] on the repository's folder.

use std::fs::{self, FileType};
use std::path::{Path, PathBuf};

use homr_kernel::RelPath;

use super::{MAX_DEPTH, MAX_FILES, manifest_dto, read_capped};
use crate::domain::{
    Entry, Listing, Manifest, ManifestError, PackageSpec, PackagesError, SkipReason, Skipped,
};
use crate::port::outbound::PackageSource;

/// The dotfiles repository, read only.
#[derive(Debug, Clone)]
pub struct RepoSource {
    root: PathBuf,
}

impl RepoSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

/// What a name found among a directory's entries is.
enum Found {
    Dir(PathBuf),
    File,
    Link,
    Special,
    Missing,
}

/// Find `rel` below `base` one part at a time, each by its exact name
/// among the directory's entries, never by opening the path: on a
/// case-insensitive disk, `Kitty` (or an accent written the other way)
/// would open another name. A link is reported, never gone through.
fn find_exact(base: &Path, rel: &RelPath) -> Result<Found, PackagesError> {
    let mut dir = base.to_path_buf();
    let parts: Vec<&str> = rel.parts().collect();
    for (i, part) in parts.iter().enumerate() {
        let Some(kind) = entry_type(&dir, part)? else {
            return Ok(Found::Missing);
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
/// it; `None` if there is none (or `dir` isn't a readable directory).
fn entry_type(dir: &Path, name: &str) -> Result<Option<FileType>, PackagesError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(PackagesError::io("listing", dir, e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| PackagesError::io("listing", dir, e))?;
        if entry.file_name().to_str() == Some(name) {
            let kind = entry
                .file_type()
                .map_err(|e| PackagesError::io("reading", &entry.path(), e))?;
            return Ok(Some(kind));
        }
    }
    Ok(None)
}

/// A walk below a package's source, bounded.
struct Walk<'a> {
    spec: &'a PackageSpec,
    listing: Listing,
    stopped: bool,
}

impl Walk<'_> {
    fn skip(&mut self, path: String, reason: SkipReason) {
        self.listing.skipped.push(Skipped { path, reason });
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
            self.skip(
                rel.map_or(String::new(), |r| r.as_str().to_owned()),
                SkipReason::TooMany,
            );
            return Ok(());
        }
        let mut entries: Vec<_> = fs::read_dir(dir)
            .map_err(|e| PackagesError::io("listing", dir, e))?
            .collect::<Result<_, _>>()
            .map_err(|e| PackagesError::io("listing", dir, e))?;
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
                if self.listing.files.len() >= MAX_FILES {
                    self.stopped = true;
                    self.skip(child.as_str().to_owned(), SkipReason::TooMany);
                    return Ok(());
                }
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
            Some(rel) => match find_exact(&self.root, rel)? {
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
            stopped: false,
        };
        let source = match &spec.source {
            None => self.root.clone(),
            Some(source) => match find_exact(&self.root, source)? {
                Found::Dir(path) => path,
                found => {
                    let reason = match found {
                        Found::Link => SkipReason::SymlinkInRepo,
                        Found::File | Found::Special => SkipReason::Special,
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
                for file in named {
                    match find_exact(&source, file)? {
                        Found::Dir(path) => walk.dir(&path, Some(file), file.parts().count())?,
                        Found::File => walk.listing.files.push(file.clone()),
                        Found::Link => {
                            walk.skip(file.as_str().to_owned(), SkipReason::SymlinkInRepo)
                        }
                        Found::Special => walk.skip(file.as_str().to_owned(), SkipReason::Special),
                        Found::Missing => walk.skip(file.as_str().to_owned(), SkipReason::NotFound),
                    }
                }
            }
        }
        walk.listing.files.sort();
        walk.listing.files.dedup();
        Ok(walk.listing)
    }
}

#[cfg(test)]
mod tests;
