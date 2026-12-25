//! The rules: what a package is, where its files go, and (in the next steps)
//! what to do about what is already there. Pure: adapters observe the world,
//! the domain decides, the application service applies the decision.

mod glob;
mod manifest;

pub use glob::Glob;
pub use manifest::{Manifest, ManifestError, Os, PackageSpec, Target};
