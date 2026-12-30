//! `init`, `clone`, `remote` and `push`, and the repository's part of
//! `status`: the git side of homr.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Write};

use anyhow::Context;
use homr_sync::domain::{
    ChangeKind, CommitMessage, Finding, Initialized, ORIGIN, PushReport, PushRequest, RemoteUrl,
    RepoStatus, SyncError, shown_remote,
};

use super::{Io, say};
use crate::bootstrap::Services;
use crate::config::{self, Env, Pointed};
use crate::output::count;
use crate::{EXIT_FAILED, EXIT_OK};

/// What `homr init` writes when the repository has no `homr.toml`: all
/// comments, so it changes nothing until edited.
pub const STARTER_MANIFEST: &str = "\
# homr.toml: how homr reads this repository. Everything in it is optional.
#
# Each folder at the top is a package, linked into ~/.config/<folder>:
#   kitty/kitty.conf -> ~/.config/kitty/kitty.conf
#
# Folders that aren't packages:
# ignore = [\"scripts\"]
#
# A package that goes somewhere else:
# [packages.zsh]
# target = \"~\"                  # zsh/.zshrc -> ~/.zshrc
#
# A package for one system only:
# [packages.hypr]
# os = [\"linux\"]
#
# Sets of packages, for homr apply --profile <name>:
# [profiles.mac]
# packages = [\"kitty\", \"zsh\"]
";

/// Past this many, the changes `status` lists are counted, not named.
const MAX_LISTED: usize = 20;

/// `homr init`: a git repository with a starter `homr.toml`, used from now
/// on.
pub fn init(services: &Services, env: &Env, io: &mut Io) -> anyhow::Result<u8> {
    let repo = io.path(&services.repo);
    match services.sync.init()? {
        Initialized::Created => say!(io, "Created a git repository in {repo}."),
        Initialized::AlreadyThere => say!(io, "{repo} is a git repository already."),
    }
    let manifest = services.repo.join("homr.toml");
    // Never over one that is there.
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&manifest)
    {
        Ok(mut file) => {
            file.write_all(STARTER_MANIFEST.as_bytes())
                .and_then(|()| file.sync_all())
                .with_context(|| format!("writing {}", io.path(&manifest)))?;
            say!(io, "Wrote a starter homr.toml.");
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("creating {}", io.path(&manifest))),
    }
    pointed(services, env, io)?;
    io.line("");
    say!(
        io,
        "Next: put each app's configuration in a folder of its own (kitty/kitty.conf goes to \
         ~/.config/kitty/kitty.conf), then homr link <folder>. To back it up: \
         homr remote <url>, then homr push."
    );
    Ok(EXIT_OK)
}

/// `homr clone <url>`: your repository, used from now on.
pub fn clone(services: &Services, url: &str, env: &Env, io: &mut Io) -> anyhow::Result<u8> {
    let url = RemoteUrl::new(url)?;
    services.sync.clone_remote(&url)?;
    say!(
        io,
        "Cloned {} into {}.",
        shown_remote(url.as_str()),
        io.path(&services.repo)
    );
    pointed(services, env, io)?;
    io.line("");
    say!(
        io,
        "Next: homr list, then homr link <package>, or homr apply --profile <name> (homr \
         profiles lists them)."
    );
    Ok(EXIT_OK)
}

/// What became of `config.toml`, said.
fn pointed(services: &Services, env: &Env, io: &mut Io) -> anyhow::Result<()> {
    match config::point_at(&services.repo, env)? {
        Pointed::Already => {}
        Pointed::Written(config) => say!(io, "homr uses it from now on ({}).", io.path(&config)),
        Pointed::Elsewhere { config, line } => say!(
            io,
            "{} names another repository: to use this one without --repo, put {line} there.",
            io.path(&config)
        ),
        Pointed::Unwritable => say!(
            io,
            "Its path can't be written in config.toml (it isn't UTF-8): use --repo to reach it."
        ),
    }
    Ok(())
}

/// `homr remote [<url>]`: show `origin`, or point it at `url`.
pub fn remote(services: &Services, url: Option<&str>, io: &mut Io) -> anyhow::Result<u8> {
    match url {
        Some(url) => {
            let url = RemoteUrl::new(url)?;
            services.sync.set_remote(&url)?;
            say!(io, "origin is now {}.", shown_remote(url.as_str()));
        }
        // Already filtered and redacted by the service.
        None => match services.sync.remote()? {
            Some(url) => say!(io, "origin: {url}"),
            None => say!(io, "No remote yet: set one with homr remote <url>."),
        },
    }
    Ok(EXIT_OK)
}

/// `homr push [-m <msg>] [--allow-secret <path>]…`.
pub fn push(
    services: &Services,
    message: Option<&CommitMessage>,
    allow_secrets: &[String],
    io: &mut Io,
) -> anyhow::Result<u8> {
    let request = PushRequest {
        message: message.cloned(),
        allow_secrets: allow_secrets.to_vec(),
    };
    let report = match services.sync.push(&request) {
        Ok(report) => report,
        Err(SyncError::SecretsFound(findings)) => {
            secrets_found(&findings, io);
            return Ok(EXIT_FAILED);
        }
        Err(e) => return Err(e.into()),
    };
    push_report(services, &report, io)?;
    Ok(EXIT_OK)
}

fn push_report(services: &Services, report: &PushReport, io: &mut Io) -> anyhow::Result<()> {
    if report.committed > 0 {
        say!(io, "Committed {}.", count(report.committed, "change"));
    }
    if report.pushed && report.set_upstream {
        say!(
            io,
            "Pushed to {ORIGIN}, and the branch follows it from now on."
        );
    } else if report.pushed {
        say!(io, "Pushed to {ORIGIN}.");
    } else if services.sync.status()?.unborn {
        say!(
            io,
            "Nothing to push yet: the repository has no commit. Add files, then homr push."
        );
    } else {
        say!(io, "Nothing to push.");
    }
    for (path, commits) in by_path(&report.let_through) {
        io.warn(&format!(
            "pushed {path} although {} (--allow-secret){}",
            commits.kind,
            commits.where_()
        ));
    }
    for path in &report.unused_allowances {
        io.warn(&format!(
            "--allow-secret {path}: nothing by that name looked like a secret"
        ));
    }
    Ok(())
}

/// Why a push stopped: each file, what it looks like, and where.
fn secrets_found(findings: &[Finding], io: &mut Io) {
    let found = by_path(findings);
    io.err_line(&format!(
        "homr: error: nothing was committed or pushed: {}:",
        if found.len() == 1 {
            "1 file looks like a secret".to_owned()
        } else {
            format!("{} files look like secrets", found.len())
        }
    ));
    for (path, seen) in &found {
        io.err_line(&format!("  {path}: {}{}", seen.kind, seen.where_()));
    }
    io.err_line(
        "Take each out (one in a commit not pushed yet has to come out of that commit too: \
         git rebase -i), or, if it is no secret, homr push --allow-secret <path>.",
    );
}

/// Where a file that looks like a secret is.
struct Seen {
    kind: &'static str,
    /// Commits not pushed yet that hold it, shortened.
    commits: Vec<String>,
    /// It is also among the changes not yet committed.
    uncommitted: bool,
}

impl Seen {
    fn where_(&self) -> String {
        let mut parts = Vec::new();
        if !self.commits.is_empty() {
            let word = if self.commits.len() == 1 {
                "commit"
            } else {
                "commits"
            };
            parts.push(format!("in {word} {}", self.commits.join(", ")));
        }
        if self.uncommitted && !parts.is_empty() {
            parts.push("and not yet committed".to_owned());
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!(" ({})", parts.join(", "))
        }
    }
}

/// Findings by path (filtered), every commit kept: one `--allow-secret`
/// covers them all.
fn by_path(findings: &[Finding]) -> BTreeMap<String, Seen> {
    let mut found: BTreeMap<String, Seen> = BTreeMap::new();
    for f in findings {
        let seen = found.entry(f.display()).or_insert_with(|| Seen {
            kind: f.kind.describe(),
            commits: Vec::new(),
            uncommitted: false,
        });
        match &f.commit {
            // git's hex: shortened as git shows it.
            Some(commit) => seen.commits.push(commit.chars().take(12).collect()),
            None => seen.uncommitted = true,
        }
    }
    found
}

/// The repository's part of `homr status`. Its state never fails the
/// command: the packages' part stands on its own.
pub fn repository(services: &Services, io: &mut Io) {
    let repo = io.path(&services.repo);
    let status = match services.sync.status() {
        Ok(status) => status,
        Err(SyncError::NotARepository) => {
            say!(
                io,
                "Repository {repo}: not a git repository yet (homr init, or homr clone <url>)"
            );
            return;
        }
        Err(e) => {
            io.warn(&format!("the repository's state is unknown: {e}"));
            return;
        }
    };
    say!(io, "Repository {repo}, on {}", status.branch_display());
    let remote = match services.sync.remote() {
        Ok(remote) => remote,
        Err(e) => {
            io.warn(&format!("the repository's remote is unknown: {e}"));
            None
        }
    };
    match &remote {
        Some(url) => say!(io, "  origin: {url}"),
        None => say!(io, "  no remote yet (homr remote <url>)"),
    }
    if let Some(line) = sync_line(&status, remote.is_some()) {
        say!(io, "  {line}");
    }
    changes(&status, io);
}

/// How the branch stands against what it follows. Counts only when they
/// mean something: never for a branch homr won't sync.
fn sync_line(status: &RepoStatus, has_remote: bool) -> Option<String> {
    if status.branch.is_none() {
        return Some("HEAD is detached: check out a branch to push or refresh".into());
    }
    if status.unborn {
        return Some("no commit yet".into());
    }
    let Some(upstream) = &status.upstream else {
        return has_remote.then(|| "no upstream yet: homr push sets one".into());
    };
    if upstream.remote != ORIGIN {
        return Some(format!(
            "follows {}, not {ORIGIN}: homr won't push or refresh it",
            shown_remote(&upstream.remote)
        ));
    }
    let name = upstream.display();
    if upstream.gone {
        return Some(format!("{name} isn't on the remote: homr push creates it"));
    }
    let line = match (upstream.ahead, upstream.behind) {
        (0, 0) => format!("up to date with {name}"),
        (ahead, 0) => format!("{} to push to {name}", count(ahead as usize, "commit")),
        (0, behind) => format!(
            "{} to pull from {name} (homr refresh)",
            count(behind as usize, "commit")
        ),
        (ahead, behind) => format!(
            "diverged from {name}: {} here, {} there; merge or rebase with git",
            count(ahead as usize, "commit"),
            behind
        ),
    };
    Some(format!("{line}, as of the last fetch"))
}

/// The changes a push would commit, named up to [`MAX_LISTED`].
fn changes(status: &RepoStatus, io: &mut Io) {
    if status.changes.is_empty() {
        say!(io, "  nothing to commit");
        return;
    }
    let conflicted = status
        .changes
        .iter()
        .filter(|c| c.kind == ChangeKind::Conflicted)
        .count();
    if conflicted > 0 {
        say!(
            io,
            "  {} unresolved: finish the merge with git",
            count(conflicted, "file")
        );
    }
    say!(
        io,
        "  {} to commit (homr push):",
        count(status.changes.len(), "change")
    );
    for change in status.changes.iter().take(MAX_LISTED) {
        let (word, from) = match &change.kind {
            ChangeKind::Added => ("added", None),
            ChangeKind::Modified => ("modified", None),
            ChangeKind::Deleted => ("deleted", None),
            ChangeKind::Renamed { .. } => ("renamed", change.renamed_from_display()),
            ChangeKind::TypeChanged => ("retyped", None),
            ChangeKind::Untracked => ("new", None),
            ChangeKind::Conflicted => ("conflict", None),
        };
        match from {
            Some(from) => say!(io, "    {word:<9} {from} → {}", change.display()),
            None => say!(io, "    {word:<9} {}", change.display()),
        }
    }
    if status.changes.len() > MAX_LISTED {
        say!(io, "    … and {} more", status.changes.len() - MAX_LISTED);
    }
}
