use std::collections::{BTreeMap, BTreeSet};

use homr_kernel::{PackageName, ProfileName};

use crate::domain::{Overview, PackagesError};

/// Looking at the packages, changing nothing.
pub trait BrowsePackages: Send + Sync {
    /// Every package (or only those in `only`, if any), each file's state,
    /// and the repository's directories that aren't packages, and why.
    fn overview(&self, only: &[PackageName]) -> Result<Overview, PackagesError>;

    /// The manifest's profiles.
    fn profiles(&self) -> Result<BTreeMap<ProfileName, BTreeSet<PackageName>>, PackagesError>;
}
