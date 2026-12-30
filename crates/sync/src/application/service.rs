use std::fmt;
use std::sync::Arc;

use crate::domain::{
    ChangeKind, CommitMessage, CommittedFile, Finding, Initialized, MAX_SCAN, Pulled, PushReport,
    PushRequest, RemoteUrl, RepoStatus, SecretKind, SyncError, scan_content, scan_name,
    shown_remote,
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

    /// What a push would send that looks like a secret: in the changes
    /// not yet committed, then in the commits not yet pushed. By name, else
    /// by content; a deleted file holds nothing any more.
    fn scan(&self, status: &RepoStatus) -> Result<Vec<Finding>, SyncError> {
        let mut findings = Vec::new();
        for change in &status.changes {
            if change.kind == ChangeKind::Deleted {
                continue;
            }
            let kind =
                self.scan_one(&change.path, || self.git.read_start(&change.path, MAX_SCAN))?;
            if let Some(kind) = kind {
                findings.push(Finding {
                    path: change.path.clone(),
                    kind,
                    commit: None,
                });
            }
        }
        // Names first; the rest read in one go, each start scanned as it
        // comes, then let go.
        let files = self.git.outgoing()?;
        let mut kinds: Vec<Option<SecretKind>> = files.iter().map(|f| scan_name(&f.path)).collect();
        let unnamed: Vec<usize> = (0..files.len()).filter(|&i| kinds[i].is_none()).collect();
        let to_read: Vec<CommittedFile> = unnamed.iter().map(|&i| files[i].clone()).collect();
        self.git
            .read_committed(&to_read, MAX_SCAN, &mut |i, start| {
                kinds[unnamed[i]] = scan_content(start);
            })?;
        for (file, kind) in files.into_iter().zip(kinds) {
            if let Some(kind) = kind {
                findings.push(Finding {
                    path: file.path,
                    kind,
                    commit: Some(file.commit),
                });
            }
        }
        Ok(findings)
    }

    /// `path`'s name, else what `read` gives of its content.
    fn scan_one(
        &self,
        path: &str,
        read: impl FnOnce() -> Result<Option<Vec<u8>>, SyncError>,
    ) -> Result<Option<SecretKind>, SyncError> {
        Ok(match scan_name(path) {
            Some(kind) => Some(kind),
            None => read()?.and_then(|start| scan_content(&start)),
        })
    }
}

/// The paths a commit of `status`'s changes still needs staged: those with
/// a part in the working tree. What git staged itself is in already, and
/// git would refuse a path it no longer has (`git mv`'s old one).
fn paths_to_stage(status: &RepoStatus) -> Vec<String> {
    status
        .changes
        .iter()
        .filter(|c| c.unstaged)
        .map(|c| c.path.clone())
        .collect()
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
        // The scan leaves out what the fetch saw: a push must go there.
        if !self.git.pushes_where_it_fetches()? {
            return Err(SyncError::SeparatePushUrl);
        }
        // Always, a first push too: fresh counts (a push behind its
        // upstream would be refused after the commit is made), and the old
        // remote's branches pruned after `homr remote <url>`, so they don't
        // hide old commits from the scan. An unreachable remote stops here,
        // before anything is committed.
        self.git.fetch()?;
        let status = self.git.status()?;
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
            let paths = paths_to_stage(&status);
            if !paths.is_empty() {
                self.git.stage(&paths)?;
            }
            let message = match &request.message {
                Some(message) => message.clone(),
                None => CommitMessage::new(DEFAULT_MESSAGE)?,
            };
            self.git.commit(&message)?;
        }
        let set_upstream = status.upstream.is_none();
        let ahead = status.upstream.as_ref().map_or(0, |u| u.ahead);
        // A gone upstream is made again by the push, commits or not.
        let gone = status.upstream.as_ref().is_some_and(|u| u.gone);
        // With no commit at all, there is nothing to push yet: git would
        // fail on `HEAD`.
        let pushed = (committed > 0 || ahead > 0 || set_upstream || gone)
            && !(status.unborn && committed == 0);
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
