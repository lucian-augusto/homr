use crate::domain::{CommitMessage, RemoteUrl, RepoStatus, SyncError};

/// git, working on the one dotfiles folder it was made for. Each method is
/// one git command (`docs/ARCHITECTURE.md` §6); what may be done is the
/// service's to decide. git's output comes back filtered, in
/// [`SyncError::Git`].
pub trait GitRepository: Send + Sync {
    /// Whether the folder is the top of a git repository.
    fn is_repository(&self) -> Result<bool, SyncError>;

    /// `git init --initial-branch=main`.
    fn init(&self) -> Result<(), SyncError>;

    /// `git clone` into the folder, which must be missing or empty.
    fn clone_remote(&self, url: &RemoteUrl) -> Result<(), SyncError>;

    /// `origin`'s URL as git has it, if there is one: raw, as it may have
    /// been set by hand.
    fn remote(&self) -> Result<Option<String>, SyncError>;

    /// Add `origin`, or point it at `url`.
    fn set_remote(&self, url: &RemoteUrl) -> Result<(), SyncError>;

    fn status(&self) -> Result<RepoStatus, SyncError>;

    /// Fetch the upstream, changing no branch.
    fn fetch(&self) -> Result<(), SyncError>;

    /// Move the branch to its upstream, only if that is a fast-forward.
    fn fast_forward(&self) -> Result<(), SyncError>;

    /// Up to `max` bytes from the start of `path` (below the repository),
    /// or `None` if it isn't a regular file (gone, a link, a folder).
    fn read_start(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, SyncError>;

    /// Stage exactly these paths (additions, changes and deletions), taken
    /// literally, not as patterns.
    fn stage(&self, paths: &[String]) -> Result<(), SyncError>;

    /// Commit what is staged, the message given on stdin.
    fn commit(&self, message: &CommitMessage) -> Result<(), SyncError>;

    /// `git push`, with `--set-upstream origin HEAD` for a branch's first.
    fn push(&self, set_upstream: bool) -> Result<(), SyncError>;
}
