//! What the sync commands are asked to do, and what they did.

use super::{CommitMessage, Finding};

/// What `homr init` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Initialized {
    Created,
    /// A git repository was there already; nothing changed.
    AlreadyThere,
}

/// What `homr refresh`'s pull did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pulled {
    UpToDate,
    /// Fast-forwarded by this many commits.
    FastForwarded {
        commits: u32,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushRequest {
    /// The commit's message; a default one if none is given.
    pub message: Option<CommitMessage>,
    /// Paths the secret scan lets through, exactly as it names them.
    pub allow_secrets: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushReport {
    /// Files committed: 0 if there was nothing to commit.
    pub committed: usize,
    /// Whether `git push` ran: not when there was nothing to push.
    pub pushed: bool,
    /// Whether the push set the branch's upstream (its first push).
    pub set_upstream: bool,
    /// Findings `--allow-secret` let through.
    pub let_through: Vec<Finding>,
    /// `--allow-secret` paths no finding had: a typo, likely.
    pub unused_allowances: Vec<String>,
}
