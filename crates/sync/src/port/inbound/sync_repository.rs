use crate::domain::{
    Initialized, Pulled, PushReport, PushRequest, RemoteUrl, RepoStatus, SyncError,
};

/// The dotfiles repository's git chores. Each call checks what git would
/// refuse, or what homr won't do, before it changes anything.
pub trait SyncRepository: Send + Sync {
    /// Make the dotfiles folder a git repository, unless it is one.
    fn init(&self) -> Result<Initialized, SyncError>;

    /// Clone `url` into the dotfiles folder; refused if it is a repository
    /// already.
    fn clone_remote(&self, url: &RemoteUrl) -> Result<(), SyncError>;

    /// The `origin` remote, safe to print (filtered and redacted).
    fn remote(&self) -> Result<Option<String>, SyncError>;

    /// Point `origin` at `url`, adding it if it isn't there.
    fn set_remote(&self, url: &RemoteUrl) -> Result<(), SyncError>;

    /// The branch, its upstream and the changes.
    fn status(&self) -> Result<RepoStatus, SyncError>;

    /// Fetch, then fast-forward to the upstream: never a merge or rebase.
    fn pull(&self) -> Result<Pulled, SyncError>;

    /// Scan the changes for secrets, commit them and push. A finding not
    /// let through stops it before anything is staged.
    fn push(&self, request: &PushRequest) -> Result<PushReport, SyncError>;
}
