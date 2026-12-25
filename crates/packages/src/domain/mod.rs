//! The rules: what a package is, where its files go, and what to do about
//! what is already there. Pure: adapters observe the world, the domain
//! decides, the application service applies the decision.

mod glob;
mod manifest;
mod plan;
mod status;

pub use glob::Glob;
pub use manifest::{Manifest, ManifestError, Os, PackageSpec, Target};
pub use plan::{
    Conflict, ConflictKind, ConflictPolicy, LinkPlan, Observed, PackageFiles, Placement,
    PlanContext, ReadyPlan, Step, UnlinkPlan, file_states, plan_link, plan_unlink, show,
};
pub use status::{FileState, PackageStatus, SkipReason, Skipped, Summary};
