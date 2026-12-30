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
    for ((path, kind), seen) in by_path(&report.let_through) {
        io.warn(&format!(
            "pushed {path} although {kind} (--allow-secret){}",
            seen.where_()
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
    let files = found
        .keys()
        .map(|(path, _)| path)
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    io.err_line(&format!(
        "homr: error: nothing was committed or pushed: {}:",
        if files == 1 {
            "1 file looks like a secret".to_owned()
        } else {
            format!("{files} files look like secrets")
        }
    ));
    for ((path, kind), seen) in &found {
        io.err_line(&format!("  {path}: {kind}{}", seen.where_()));
    }
    io.err_line(
        "Take each out (one in a commit not pushed yet has to come out of that commit too: \
         git rebase -i), or, if it is no secret, homr push --allow-secret <path>.",
    );
}

/// Where a file that looks like a secret is.
struct Seen {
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

/// Findings by path (filtered) and kind, every commit kept: one
/// `--allow-secret` covers a path, so each kind it holds is said, with
/// where, and none hides behind another.
fn by_path(findings: &[Finding]) -> BTreeMap<(String, &'static str), Seen> {
    let mut found: BTreeMap<(String, &'static str), Seen> = BTreeMap::new();
    for f in findings {
        let seen = found
            .entry((f.display(), f.kind.describe()))
            .or_insert_with(|| Seen {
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
    // `None` when it couldn't be read: then nothing is said of it, rather
    // than "no remote".
    let remote = match services.sync.remote() {
        Ok(remote) => Some(remote),
        Err(e) => {
            io.warn(&format!("the repository's remote is unknown: {e}"));
            None
        }
    };
    match &remote {
        Some(Some(url)) => say!(io, "  origin: {url}"),
        Some(None) => say!(io, "  no remote yet (homr remote <url>)"),
        None => {}
    }
    let has_remote = matches!(remote, Some(Some(_)));
    if let Some(line) = sync_line(&status, has_remote) {
        say!(io, "  {line}");
    }
    // `homr push` is offered only when it could go ahead.
    let pushable = has_remote && status.push_blocked().is_none();
    changes(&status, pushable, io);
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
            "{} to pull from {name} (git pull --ff-only)",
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
fn changes(status: &RepoStatus, pushable: bool, io: &mut Io) {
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
    let hint = if pushable { " (homr push)" } else { "" };
    say!(
        io,
        "  {} to commit{hint}:",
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

#[cfg(test)]
mod tests {
    use homr_sync::domain::{SecretKind, Upstream};

    use super::*;

    fn on(branch: Option<&str>, upstream: Option<(&str, u32, u32, bool)>) -> RepoStatus {
        RepoStatus {
            branch: branch.map(str::to_owned),
            unborn: false,
            upstream: upstream.map(|(remote, ahead, behind, gone)| Upstream {
                name: format!("{remote}/main"),
                remote: remote.into(),
                ahead,
                behind,
                gone,
            }),
            changes: Vec::new(),
        }
    }

    /// Review of #23, finding 4: every way a branch can stand.
    #[test]
    fn how_a_branch_stands() {
        let fresh = ", as of the last fetch";
        let mut unborn = on(Some("main"), None);
        unborn.unborn = true;
        let cases: Vec<(RepoStatus, bool, Option<String>)> = vec![
            (
                on(None, Some(("origin", 1, 0, false))),
                true,
                Some("HEAD is detached: check out a branch to push or refresh".into()),
            ),
            (unborn, true, Some("no commit yet".into())),
            (
                on(Some("main"), None),
                true,
                Some("no upstream yet: homr push sets one".into()),
            ),
            (on(Some("main"), None), false, None),
            (
                on(Some("main"), Some(("https://me:pw@host/x", 3, 0, false))),
                true,
                Some(
                    "follows https://***@host/x, not origin: homr won't push or refresh it".into(),
                ),
            ),
            (
                on(Some("main"), Some(("origin", 0, 0, true))),
                true,
                Some("origin/main isn't on the remote: homr push creates it".into()),
            ),
            (
                on(Some("main"), Some(("origin", 0, 0, false))),
                true,
                Some(format!("up to date with origin/main{fresh}")),
            ),
            (
                on(Some("main"), Some(("origin", 2, 0, false))),
                true,
                Some(format!("2 commits to push to origin/main{fresh}")),
            ),
            (
                on(Some("main"), Some(("origin", 0, 1, false))),
                true,
                Some(format!(
                    "1 commit to pull from origin/main (git pull --ff-only){fresh}"
                )),
            ),
            (
                on(Some("main"), Some(("origin", 2, 3, false))),
                true,
                Some(format!(
                    "diverged from origin/main: 2 commits here, 3 there; merge or rebase with \
                     git{fresh}"
                )),
            ),
        ];
        for (status, has_remote, want) in cases {
            assert_eq!(sync_line(&status, has_remote), want, "{status:?}");
        }
    }

    /// Review of #23, finding 1: one path, two kinds in two commits: each
    /// is said, with its own commit.
    #[test]
    fn each_kind_a_path_holds_is_kept_apart() {
        let at = |kind, commit: Option<&str>| Finding {
            path: "notes.txt".into(),
            kind,
            commit: commit.map(str::to_owned),
        };
        let found = by_path(&[
            at(SecretKind::GitHubToken, Some("aaaaaaaaaaaaaaaa")),
            at(SecretKind::PrivateKey, Some("bbbbbbbbbbbbbbbb")),
            at(SecretKind::PrivateKey, None),
        ]);
        let said: Vec<String> = found
            .iter()
            .map(|((path, kind), seen)| format!("{path}: {kind}{}", seen.where_()))
            .collect();
        assert_eq!(
            said,
            [
                "notes.txt: it holds a private key (in commit bbbbbbbbbbbb, and not yet \
                 committed)",
                "notes.txt: it holds what looks like a GitHub token (in commit aaaaaaaaaaaa)",
            ]
        );
    }
}
