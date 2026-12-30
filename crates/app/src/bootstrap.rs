//! The composition root: every adapter built once, and the services that
//! use them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use homr_packages::adapter::fs::{HomeFs, RepoSource, StateFile};
use homr_packages::application::PackagesService;
use homr_packages::domain::Os;
use homr_packages::port::inbound::{BrowsePackages, LinkPackages};
use homr_sync::adapter::git_cli::GitCli;
use homr_sync::application::SyncService;
use homr_sync::port::inbound::SyncRepository;

use crate::config::Env;

/// The system homr was built for: packages for others are left out.
pub const OS: Os = if cfg!(target_os = "macos") {
    Os::MacOs
} else if cfg!(target_os = "linux") {
    Os::Linux
} else {
    Os::Other
};

/// What the commands use.
#[derive(Clone)]
pub struct Services {
    pub browse: Arc<dyn BrowsePackages>,
    pub link: Arc<dyn LinkPackages>,
    pub sync: Arc<dyn SyncRepository>,
    /// The repository, as homr was told it.
    pub repo: PathBuf,
    /// `$HOME` as the plans give paths (its real path), to print `~/…`.
    pub home: PathBuf,
}

impl std::fmt::Debug for Services {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Services")
            .field("home", &self.home)
            .finish_non_exhaustive()
    }
}

pub fn wire(env: &Env, repo: &Path) -> anyhow::Result<Services> {
    let home = env.home()?;
    let packages = Arc::new(PackagesService::new(
        Arc::new(RepoSource::new(repo)),
        Arc::new(HomeFs::new(home, repo)),
        Arc::new(StateFile::new(env.state_file()?)),
        OS,
    ));
    Ok(Services {
        browse: packages.clone(),
        link: packages,
        sync: Arc::new(SyncService::new(Arc::new(GitCli::new(
            repo.to_path_buf(),
            env.vars.clone(),
        )))),
        repo: repo.to_path_buf(),
        home: std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf()),
    })
}
