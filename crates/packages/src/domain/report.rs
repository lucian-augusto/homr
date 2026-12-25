//! What the inbound ports take and give back.

use homr_kernel::{PackageName, ProfileName};

use super::{ConflictPolicy, LinkPlan, PackageStatus, UnlinkPlan, Warning};

/// The packages, each file's state, and what to tell the user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overview {
    pub packages: Vec<PackageStatus>,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRequest {
    pub packages: Vec<PackageName>,
    pub policy: ConflictPolicy,
    pub dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlinkRequest {
    pub packages: Vec<PackageName>,
    pub dry_run: bool,
}

/// `apply`: link this machine's selection, or a profile's packages (which
/// then become the selection).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyRequest {
    pub profile: Option<ProfileName>,
    pub policy: ConflictPolicy,
    pub dry_run: bool,
}

/// What became of a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Asked for a dry run: nothing changed.
    DryRun,
    /// The plan has conflicts: nothing changed.
    Refused,
    /// Every step was made, and the selection saved.
    Applied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkReport {
    pub plan: LinkPlan,
    pub outcome: Outcome,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlinkReport {
    pub plan: UnlinkPlan,
    pub outcome: Outcome,
    pub warnings: Vec<Warning>,
}
