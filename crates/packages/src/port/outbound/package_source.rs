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
    /// below `source`. Links in the repository are never followed, and the
    /// walk is bounded; what it passes over is in [`Listing::skipped`].
    fn files(&self, spec: &PackageSpec) -> Result<Listing, PackagesError>;
}
