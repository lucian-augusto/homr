//! The rules: what a package is, where its files go, and what to do about
//! what is already there. Pure: adapters observe the world, the domain
//! decides, the application service applies the decision.

mod error;
mod found;
mod glob;
mod manifest;
mod plan;
mod report;
mod selection;
mod status;
mod warning;

pub use error::PackagesError;
pub use found::{Entry, Listing, Located, Scan, locate};
pub use glob::Glob;
pub use manifest::{Absence, Manifest, ManifestError, Os, PackageSpec, Target};
pub use plan::{
    Conflict, ConflictKind, ConflictPolicy, LinkPlan, Observed, PackageFiles, Placement,
    PlanContext, ReadyPlan, Removal, Step, UnlinkPlan, deleted_files, file_states, plan_link,
    plan_unlink, show,
};
pub use report::{
    ApplyRequest, LinkReport, LinkRequest, Outcome, Overview, UnlinkReport, UnlinkRequest,
};
pub use selection::Selection;
pub use status::{FileState, PackageStatus, SkipReason, Skipped, Summary};
pub use warning::Warning;
