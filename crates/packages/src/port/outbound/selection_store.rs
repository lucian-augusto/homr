use crate::domain::{PackagesError, Selection};

/// Where this machine keeps its selection, outside the repository.
pub trait SelectionStore: Send + Sync {
    /// The saved selection: an empty one if nothing was saved yet.
    fn load(&self) -> Result<Selection, PackagesError>;

    /// Load, `change` and save the selection as one step, under a lock:
    /// two homr processes at once can't lose each other's change. Gives
    /// back what was saved.
    fn update(&self, change: &mut dyn FnMut(&mut Selection)) -> Result<Selection, PackagesError>;
}
