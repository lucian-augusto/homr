use homr_kernel::RelPath;

use crate::domain::{Entry, Listing, Manifest, PackageSpec, PackagesError};

/// The dotfiles repository, read only.
pub trait PackageSource: Send + Sync {
    /// The manifest: [`Manifest::default`] if there is no `homr.toml`.
    fn manifest(&self) -> Result<Manifest, PackagesError>;

    /// The entries of a directory of the repository (`None` for its root),
    /// named exactly as on disk; none if it doesn't exist.
    fn entries(&self, dir: Option<&RelPath>) -> Result<Vec<Entry>, PackagesError>;

    /// A package's files, relative to its source: those in `files` (a
    /// directory there stands for everything below it), else everything
    /// below `source`. Each part of `source` and of a `files` entry is
    /// found by its exact name among the directory's entries, never by
    /// opening the path: on a case-insensitive disk, `Kitty` or a
    /// differently written accent would open another name. One not found
    /// so is [`crate::domain::SkipReason::NotFound`]. Links in the
    /// repository are never followed, and the walk is bounded; what it
    /// passes over is in [`Listing::skipped`]. Only `spec`'s own `ignore`
    /// (and the names never linked) apply below the source, never the
    /// manifest's top-level `ignore`: the service asks for a folder that
    /// list ignores when it unlinks a package that was selected before.
    fn files(&self, spec: &PackageSpec) -> Result<Listing, PackagesError>;
}
