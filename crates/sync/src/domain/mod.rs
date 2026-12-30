//! The rules: which remotes git may be pointed at, what a commit message
//! may hold, what the repository's status allows, and what looks like a
//! secret. Pure: the `git_cli` adapter observes, the domain decides.

mod commit_message;
mod error;
mod remote_url;
mod repo_status;
mod report;
mod secrets;

pub use commit_message::CommitMessage;
pub use error::{BadName, SyncError, shown_remote};
pub use remote_url::{RemoteKind, RemoteUrl};
pub use repo_status::{
    Change, ChangeKind, CommittedFile, ORIGIN, PullBlocked, PushBlocked, RepoStatus, Upstream,
};
pub use report::{Initialized, Pulled, PushReport, PushRequest};
pub use secrets::{Finding, MAX_SCAN, SecretKind, scan_content, scan_name, unallowed};
