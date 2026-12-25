use crate::domain::{
    ApplyRequest, LinkReport, LinkRequest, PackagesError, UnlinkReport, UnlinkRequest,
};

/// Linking and unlinking. Each call plans first, from what is there now;
/// it changes something only if it isn't a dry run and, for linking, the
/// plan has no conflict. The selection changes only when the plan was
/// carried out in full.
pub trait LinkPackages: Send + Sync {
    /// Link these packages, and add them to this machine's selection.
    fn link(&self, request: &LinkRequest) -> Result<LinkReport, PackagesError>;

    /// Remove these packages' links (those of files deleted from the
    /// repository included), and drop them from the selection.
    fn unlink(&self, request: &UnlinkRequest) -> Result<UnlinkReport, PackagesError>;

    /// Link the selection, or a profile's packages, which then become the
    /// selection.
    fn apply(&self, request: &ApplyRequest) -> Result<LinkReport, PackagesError>;
}
