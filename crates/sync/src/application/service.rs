use std::fmt;
use std::sync::Arc;

use crate::domain::{
    ChangeKind, CommitMessage, Finding, Initialized, MAX_SCAN, Pulled, PushReport, PushRequest,
    RemoteUrl, RepoStatus, SyncError, scan_content, scan_name, shown_remote,
};
use crate::port::inbound::SyncRepository;
use crate::port::outbound::GitRepository;

/// The message of a commit `homr push` makes without `-m`.
const DEFAULT_MESSAGE: &str = "Update dotfiles";

/// Application service: implements [`SyncRepository`] with a
/// [`GitRepository`]. It asks git what the repository looks like, lets the
/// domain decide, then has git do it.
pub struct SyncService {
    git: Arc<dyn GitRepository>,
}

impl fmt::Debug for SyncService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncService").finish_non_exhaustive()
    }
}

impl SyncService {
    pub fn new(git: Arc<dyn GitRepository>) -> Self {
        Self { git }
    }

    fn require_repository(&self) -> Result<(), SyncError> {
        if self.git.is_repository()? {
            Ok(())
        } else {
            Err(SyncError::NotARepository)
        }
    }

    /// What the changes hold that looks like a secret: by name, else by
    /// content. Deleted files hold nothing any more.
    fn scan(&self, status: &RepoStatus) -> Result<Vec<Finding>, SyncError> {
        let mut findings = Vec::new();
        for change in &status.changes {
            if change.kind == ChangeKind::Deleted {
                continue;
            }
            let kind = match scan_name(&change.path) {
                Some(kind) => Some(kind),
                None => self
                    .git
                    .read_start(&change.path, MAX_SCAN)?
                    .and_then(|start| scan_content(&start)),
            };
            if let Some(kind) = kind {
                findings.push(Finding {
                    path: change.path.clone(),
                    kind,
                });
            }
        }
        Ok(findings)
    }
}

/// Every path a commit of `status`'s changes touches: a rename's old path
/// too, so its deletion is staged.
fn paths_to_stage(status: &RepoStatus) -> Vec<String> {
    let mut paths = Vec::new();
    for change in &status.changes {
        if let ChangeKind::Renamed { from } = &change.kind {
            paths.push(from.clone());
        }
        paths.push(change.path.clone());
    }
    paths
}

impl SyncRepository for SyncService {
    fn init(&self) -> Result<Initialized, SyncError> {
        if self.git.is_repository()? {
            return Ok(Initialized::AlreadyThere);
        }
        self.git.init()?;
        Ok(Initialized::Created)
    }

    fn clone_remote(&self, url: &RemoteUrl) -> Result<(), SyncError> {
        if self.git.is_repository()? {
            return Err(SyncError::AlreadyARepository);
        }
        self.git.clone_remote(url)
    }

    fn remote(&self) -> Result<Option<String>, SyncError> {
        self.require_repository()?;
        Ok(self.git.remote()?.as_deref().map(shown_remote))
    }

    fn set_remote(&self, url: &RemoteUrl) -> Result<(), SyncError> {
        self.require_repository()?;
        self.git.set_remote(url)
    }

    fn status(&self) -> Result<RepoStatus, SyncError> {
        self.require_repository()?;
        self.git.status()
    }

    fn pull(&self) -> Result<Pulled, SyncError> {
        self.require_repository()?;
        // What needs no network is checked before fetching.
        if let Some(blocked) = self.git.status()?.pull_blocked() {
            return Err(SyncError::PullBlocked(blocked));
        }
        self.git.fetch()?;
        let status = self.git.status()?;
        if let Some(blocked) = status.pull_blocked() {
            return Err(SyncError::PullBlocked(blocked));
        }
        match status.upstream.map_or(0, |u| u.behind) {
            0 => Ok(Pulled::UpToDate),
            commits => {
                self.git.fast_forward()?;
                Ok(Pulled::FastForwarded { commits })
            }
        }
    }

    fn push(&self, request: &PushRequest) -> Result<PushReport, SyncError> {
        self.require_repository()?;
        if self.git.remote()?.is_none() {
            return Err(SyncError::NoRemote);
        }
        let mut status = self.git.status()?;
        if status.upstream.is_some() {
            // Fresh counts: a push behind its upstream would be refused
            // after the commit is made.
            self.git.fetch()?;
            status = self.git.status()?;
        }
        if let Some(blocked) = status.push_blocked() {
            return Err(SyncError::PushBlocked(blocked));
        }

        let findings = self.scan(&status)?;
        let (let_through, stopped): (Vec<Finding>, Vec<Finding>) = findings
            .into_iter()
            .partition(|f| request.allow_secrets.contains(&f.path));
        if !stopped.is_empty() {
            return Err(SyncError::SecretsFound(stopped));
        }
        let unused_allowances = request
            .allow_secrets
            .iter()
            .filter(|a| !let_through.iter().any(|f| &f.path == *a))
            .cloned()
            .collect();

        let committed = status.changes.len();
        if committed > 0 {
            self.git.stage(&paths_to_stage(&status))?;
            let message = match &request.message {
                Some(message) => message.clone(),
                None => CommitMessage::new(DEFAULT_MESSAGE)?,
            };
            self.git.commit(&message)?;
        }
        let set_upstream = status.upstream.is_none();
        let ahead = status.upstream.as_ref().map_or(0, |u| u.ahead);
        let pushed = committed > 0 || ahead > 0 || set_upstream;
        if pushed {
            self.git.push(set_upstream)?;
        }
        Ok(PushReport {
            committed,
            pushed,
            set_upstream: pushed && set_upstream,
            let_through,
            unused_allowances,
        })
    }
}

#[cfg(test)]
mod tests;
