//! This machine's choice of packages.

use std::collections::BTreeSet;

use homr_kernel::{PackageName, ProfileName};

/// This machine's choice: the packages it keeps linked, and the profile it
/// last applied. Kept outside the repository, as it differs per machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub active: BTreeSet<PackageName>,
    pub profile: Option<ProfileName>,
}

impl Selection {
    pub fn is_active(&self, name: &PackageName) -> bool {
        self.active.contains(name)
    }
}
