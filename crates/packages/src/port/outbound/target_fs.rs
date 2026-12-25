use std::path::Path;

use crate::domain::{Observed, PackagesError, PlanContext, ReadyPlan, Removal, Scan};

/// The file system where links go: looking, and changing what a plan says.
pub trait TargetFs: Send + Sync {
    /// `$HOME` and the repository, both canonical.
    fn context(&self) -> Result<PlanContext, PackagesError>;

    /// What is at `path`, without following a link there. A link's `hops`
    /// follow the contract on [`Observed::Link`].
    fn observe(&self, path: &Path) -> Observed;

    /// The links below `dir` (none if it doesn't exist): a walk that
    /// follows no link and never enters the repository, bounded like the
    /// repository's walk; [`Scan::complete`] says whether it stopped early.
    fn links_below(&self, dir: &Path) -> Result<Scan, PackagesError>;

    /// Make each step of the plan that changes something, in order. Never
    /// overwrites: if a target no longer is what the plan saw, that step
    /// fails ([`PackagesError::Changed`]). Stops at the first failure,
    /// saying how far it got ([`PackagesError::PartlyApplied`]).
    fn apply(&self, plan: &ReadyPlan) -> Result<(), PackagesError>;

    /// Remove these links. Each is removed only if it still is a link whose
    /// text is [`Removal::dest`], as planned; anything else there (a link
    /// put back pointing elsewhere, a file) fails with
    /// [`PackagesError::Changed`] and is kept. Directories left empty are
    /// removed too, up to the package's target, never `$HOME`. Stops at the
    /// first failure, like [`TargetFs::apply`].
    fn remove(&self, links: &[Removal]) -> Result<(), PackagesError>;
}
