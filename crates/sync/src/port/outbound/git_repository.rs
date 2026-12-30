#[cfg(doc)]
use crate::domain::Upstream;
use crate::domain::{CommitMessage, CommittedFile, RemoteUrl, RepoStatus, SyncError};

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

    /// Add `origin`, or point it at `url`. Refused
    /// ([`SyncError::SeparatePushUrl`]) if `origin` has a push URL of its
    /// own, which would keep pushes going to the old one.
    fn set_remote(&self, url: &RemoteUrl) -> Result<(), SyncError>;

    /// The branch, its upstream and the changes. An upstream the remote no
    /// longer has (once a fetch pruned it) is [`Upstream::gone`], its remote
    /// still named.
    fn status(&self) -> Result<RepoStatus, SyncError>;

    /// Whether a push to `origin` goes to exactly the one URL it fetches
    /// from: no push URL of its own, no second URL, no push-only rewrite.
    /// The scan leaves out what the fetch saw there, so a push anywhere
    /// else could send commits nobody scanned.
    fn pushes_where_it_fetches(&self) -> Result<bool, SyncError>;
    /// Fetch every branch from `origin`, changing no local branch, and
    /// prune the references to what it no longer has, whatever the
    /// configured fetch covers: afterwards `origin`'s references are what it
    /// holds, so after `homr remote <url>` the old remote's branches don't
    /// pass for the new one's.
    fn fetch(&self) -> Result<(), SyncError>;

    /// Move the branch to its upstream, only if that is a fast-forward.
    fn fast_forward(&self) -> Result<(), SyncError>;

    /// Up to `max` bytes from the start of `path` (below the repository),
    /// or `None` if it isn't a regular file (gone, a link, a folder).
    fn read_start(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, SyncError>;

    /// The files that the commits a push would send add or change
    /// (deletions left out): the commits not on the upstream or, without
    /// one, on no `origin` branch.
    fn outgoing(&self) -> Result<Vec<CommittedFile>, SyncError>;

    /// For each of `files` with a [`CommittedFile::blob`] (a link or a
    /// submodule has none), up to `max` bytes from its start as its commit
    /// holds it, handed to `each` with the file's index as it is read: one
    /// at a time, never all held at once. A blob several files share is
    /// read once. A blob git can't find is an error, not a file skipped.
    fn read_committed(
        &self,
        files: &[CommittedFile],
        max: usize,
        each: &mut dyn FnMut(usize, &[u8]),
    ) -> Result<(), SyncError>;

    /// Stage exactly these paths, each with a part in the working tree not
    /// yet staged (a change, an addition or a deletion), taken literally,
    /// not as patterns.
    fn stage(&self, paths: &[String]) -> Result<(), SyncError>;

    /// Commit what is staged, the message given on stdin.
    fn commit(&self, message: &CommitMessage) -> Result<(), SyncError>;

    /// Push `HEAD` to `origin`: to the branch the upstream names there
    /// (gone or not), or, with `set_upstream`, for a branch's first push,
    /// to one of its name, which becomes its upstream. Submodules are not
    /// pushed.
    fn push(&self, set_upstream: bool) -> Result<(), SyncError>;
}
