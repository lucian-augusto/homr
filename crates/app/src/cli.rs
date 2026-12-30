//! The command line (see `docs/ARCHITECTURE.md` §8).

use std::path::PathBuf;

use clap::{Args, CommandFactory, Parser, Subcommand};
use homr_kernel::{PackageName, ProfileName};
use homr_packages::domain::ConflictPolicy;
use homr_sync::domain::CommitMessage;

const AFTER_HELP: &str = "\
The repository is --repo, else `repo` in ~/.config/homr/config.toml
($XDG_CONFIG_HOME/homr if set), else ~/dotfiles:

    repo = \"~/dotfiles\"

What this machine has linked is kept in ~/.local/state/homr/state.toml
($XDG_STATE_HOME/homr if set), never in the repository.

Exit status: 0 when done; 1 on an error, or when a plan has conflicts
(then nothing changed); 2 for a command line homr can't read. A closed
pipe (homr list | head -1) doesn't change it; any other failure to print
is 1 for list, status and profiles, whose report is their result.";

#[derive(Debug, Parser)]
#[command(
    name = "homr",
    version,
    about = "Keep your dotfiles in one git repository and link the ones you want into place",
    after_help = AFTER_HELP
)]
pub struct Cli {
    /// The dotfiles repository.
    #[arg(long, global = true, value_name = "PATH")]
    pub repo: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Make the repository a git repository, with a starter homr.toml, and
    /// use it.
    Init,
    /// Clone your dotfiles repository, and use it.
    Clone {
        /// Where it is: https://, ssh://, user@host:path or a local path.
        // Read as text: clap would quote a refused value, credentials and
        // all; homr's own check shows it redacted.
        #[arg(value_name = "URL")]
        url: String,
    },
    /// Show the remote homr pushes to and pulls from (origin), or set it.
    Remote {
        #[arg(value_name = "URL")]
        url: Option<String>,
    },
    /// Packages: whether selected here, linked or in conflict.
    List,
    /// Each file's state, for every package or those named, and the
    /// repository's.
    Status {
        #[arg(value_name = "PACKAGE", value_parser = package)]
        packages: Vec<PackageName>,
    },
    /// Link packages, and select them on this machine.
    Link {
        #[arg(value_name = "PACKAGE", required = true, value_parser = package)]
        packages: Vec<PackageName>,
        #[command(flatten)]
        conflicts: Conflicts,
        #[command(flatten)]
        dry_run: DryRun,
    },
    /// Remove packages' links, and drop them from this machine's selection.
    Unlink {
        #[arg(value_name = "PACKAGE", required = true, value_parser = package)]
        packages: Vec<PackageName>,
        #[command(flatten)]
        dry_run: DryRun,
    },
    /// Link this machine's selection, or a profile's packages (which then
    /// become the selection).
    Apply {
        /// Link this profile's packages.
        #[arg(long, value_name = "NAME", value_parser = profile)]
        profile: Option<ProfileName>,
        #[command(flatten)]
        conflicts: Conflicts,
        #[command(flatten)]
        dry_run: DryRun,
    },
    /// The profiles in homr.toml.
    Profiles,
    /// Commit every change in the repository and push it to origin, after
    /// a scan for secrets.
    #[command(visible_alias = "update")]
    Push {
        /// The commit's message (default: "Update dotfiles").
        #[arg(short, long, value_name = "TEXT", value_parser = message)]
        message: Option<CommitMessage>,
        /// Push this file although it looks like a secret (its path in the
        /// repository, exactly). Repeat for more.
        #[arg(long = "allow-secret", value_name = "PATH")]
        allow_secret: Vec<String>,
    },
}

/// What to do about something already where a link should go.
#[derive(Debug, Args)]
pub struct Conflicts {
    /// Move what is there aside (to `<name>.homr-backup`), then link.
    #[arg(long, conflicts_with = "adopt")]
    pub backup: bool,
    /// Move your file into the repository, over the package's copy, then
    /// link. Commit first: uncommitted changes to the package's copy are lost.
    #[arg(long)]
    pub adopt: bool,
}

impl Conflicts {
    pub fn policy(&self) -> ConflictPolicy {
        match (self.backup, self.adopt) {
            (true, _) => ConflictPolicy::Backup,
            (_, true) => ConflictPolicy::Adopt,
            _ => ConflictPolicy::Refuse,
        }
    }
}

#[derive(Debug, Args)]
pub struct DryRun {
    /// Show what would happen; change nothing.
    #[arg(long = "dry-run")]
    pub on: bool,
}

fn package(text: &str) -> Result<PackageName, String> {
    PackageName::new(text).map_err(|e| e.to_string())
}

fn message(text: &str) -> Result<CommitMessage, String> {
    CommitMessage::new(text).map_err(|e| e.to_string())
}

fn profile(text: &str) -> Result<ProfileName, String> {
    ProfileName::new(text).map_err(|e| e.to_string())
}

/// The top-level help, as `homr --help` prints it.
pub fn help() -> String {
    Cli::command().render_help().to_string()
}

#[cfg(test)]
mod tests;
