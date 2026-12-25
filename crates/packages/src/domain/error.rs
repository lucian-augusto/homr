//! What can go wrong in the packages feature.

use std::path::Path;

use homr_kernel::{KernelError, PackageName, ProfileName};

use super::{ManifestError, Os, show};

/// What can go wrong in the packages feature. Adapters translate I/O errors
/// into it. Every path and name in it that came from outside homr is
/// already filtered through `text::plain` (paths are kept as shown, not as
/// `PathBuf`s), so the message is safe to print as it is.
#[derive(Debug, thiserror::Error)]
pub enum PackagesError {
    #[error("the dotfiles repository {0} doesn't exist or isn't a directory")]
    RepoMissing(String),
    #[error("homr.toml: {0}")]
    Manifest(#[from] ManifestError),
    #[error("no package named {0} in the repository")]
    UnknownPackage(PackageName),
    #[error("no profile named {0} in homr.toml")]
    UnknownProfile(ProfileName),
    #[error("profile {profile} names package {package}, which the repository doesn't have")]
    ProfileNamesUnknownPackage {
        profile: ProfileName,
        package: PackageName,
    },
    #[error("package {package} is only for {only}, and this is {os}")]
    NotForThisOs {
        package: PackageName,
        only: String,
        os: Os,
    },
    /// A declared `source` or `files` entry matches a name in the
    /// repository only in another case (issue #7). On a case-insensitive
    /// disk it would open that one anyway, and on Linux nothing: either way
    /// not what was written.
    #[error(
        "package {package}: {what} {written:?} isn't in the repository; did you mean {real:?}? \
         (names must match exactly, case included)"
    )]
    WrongCase {
        package: PackageName,
        what: &'static str,
        written: String,
        real: String,
    },
    /// A selected package's folder is now a declared package's source, with
    /// the same target: the links there are that package's now.
    #[error(
        "{package} is no package now: its folder and target are package {by}'s, \
         and so are the links there; unlink {by} instead"
    )]
    TakenOver {
        package: PackageName,
        by: PackageName,
    },
    #[error("{0}")]
    Invalid(#[from] KernelError),
    #[error("state file: {0}")]
    State(String),
    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    /// The file system no longer looked as planned when a step ran: the
    /// adapter never overwrites, so nothing was lost.
    #[error("{path} changed since homr looked at it; nothing there was overwritten")]
    Changed { path: String },
    /// Applying stopped at a failure. The steps before it were made; none
    /// after it.
    #[error("stopped after {done} of {total} changes: {cause}")]
    PartlyApplied {
        done: usize,
        total: usize,
        #[source]
        cause: Box<PackagesError>,
    },
    #[error("symbolic links aren't supported on this platform")]
    Unsupported,
}

impl PackagesError {
    pub fn io(action: &'static str, path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            action,
            path: show(path),
            source,
        }
    }

    pub fn changed(path: &Path) -> Self {
        Self::Changed { path: show(path) }
    }
}
