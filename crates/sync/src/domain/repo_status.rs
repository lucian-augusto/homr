//! The repository as git sees it, and what that allows.

use homr_kernel::text;

use super::shown_remote;

/// The repository's state: its branch, how it stands against its upstream,
/// and what changed. Branch and paths are kept as git gave them: print
/// them through `text::plain` ([`RepoStatus::branch_display`],
/// [`Change::display`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoStatus {
    /// `None` when `HEAD` is detached.
    pub branch: Option<String>,
    /// The branch has no commit yet (a new or freshly cloned empty
    /// repository): there is nothing to push until one is made.
    pub unborn: bool,
    /// `None` when the branch has no upstream.
    pub upstream: Option<Upstream>,
    pub changes: Vec<Change>,
}

/// The one remote homr fetches from and pushes to.
pub const ORIGIN: &str = "origin";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    /// As git names it: `origin/main`.
    pub name: String,
    /// The remote it is on: homr syncs with [`ORIGIN`] only.
    pub remote: String,
    /// Commits here that the upstream lacks.
    pub ahead: u32,
    /// Commits there that this branch lacks.
    pub behind: u32,
    /// The remote no longer has it (a fetch pruned it): no counts, and a
    /// push makes it again.
    pub gone: bool,
}

impl Upstream {
    /// The upstream's name for the terminal.
    pub fn display(&self) -> String {
        text::plain(&self.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Below the repository, as git gave it.
    pub path: String,
    pub kind: ChangeKind,
    /// Whether the working tree holds a part of it not yet staged (an
    /// untracked file does). What git staged itself (`git mv`, `git rm`,
    /// `git rm --cached`) has none: it is committed as it is.
    pub unstaged: bool,
}

impl Change {
    pub fn display(&self) -> String {
        text::plain(&self.path)
    }

    /// For a rename, the old path for the terminal.
    pub fn renamed_from_display(&self) -> Option<String> {
        match &self.kind {
            ChangeKind::Renamed { from } => Some(text::plain(from)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    /// From this path, as git gave it.
    Renamed {
        from: String,
    },
    /// A file became a link, or the other way round.
    TypeChanged,
    Untracked,
    /// A merge left it unresolved.
    Conflicted,
}

/// A file a commit not yet pushed adds or changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedFile {
    /// The commit, as git names it (its id).
    pub commit: String,
    /// Below the repository, as git gave it.
    pub path: String,
    /// Its content's id, if it is a regular file there: a link or a
    /// submodule has no content to scan.
    pub blob: Option<String>,
}

/// Why a fast-forward pull (fetch, then `merge --ff-only`) can't go ahead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullBlocked {
    /// `HEAD` isn't on a branch.
    Detached,
    /// The branch has no upstream to pull from.
    NoUpstream,
    /// Both sides have commits the other lacks: a fast-forward can't join
    /// them, and homr never merges for you.
    Diverged { ahead: u32, behind: u32 },
    /// A merge was left unresolved.
    Conflicted(usize),
    /// The branch follows a remote other than `origin`, which homr doesn't
    /// fetch: its counts would be stale.
    NotOrigin { remote: String },
    /// The upstream isn't on the remote (deleted there, or a new, empty
    /// remote): nothing to pull.
    Gone { name: String },
}

impl PullBlocked {
    pub fn describe(&self) -> String {
        match self {
            Self::Detached => "HEAD isn't on a branch: check one out first".into(),
            Self::NoUpstream => {
                "the branch has no upstream: push it once (homr push) or set one with git".into()
            }
            Self::Diverged { ahead, behind } => format!(
                "this branch and its upstream have diverged ({} here, {} there): homr only \
                 fast-forwards; merge or rebase with git, then refresh",
                count(*ahead as usize, "commit"),
                count(*behind as usize, "commit")
            ),
            Self::Conflicted(n) => format!(
                "{} left from an unresolved merge: resolve them with git first",
                count(*n, "file")
            ),
            Self::NotOrigin { remote } => format!(
                "the branch follows the remote {:?}, and homr syncs with {ORIGIN:?} only: \
                 point the branch at {ORIGIN:?}, or use git",
                shown_remote(remote)
            ),
            Self::Gone { name } => format!(
                "the upstream {:?} isn't on the remote: push to create it (homr push)",
                text::plain(name)
            ),
        }
    }
}

/// Why `homr push` can't go ahead, before anything is staged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushBlocked {
    /// `HEAD` isn't on a branch.
    Detached,
    /// Files with merge conflicts, still unresolved.
    Conflicted(usize),
    /// The upstream has commits this branch doesn't: a push would be
    /// refused (`ahead` may be 0).
    Behind { ahead: u32, behind: u32 },
    /// The branch follows a remote other than `origin`.
    NotOrigin { remote: String },
    /// An untracked folder that is a git repository of its own (a plugin
    /// cloned in place): git would commit only a link to it, not its files.
    Nested { path: String },
}

impl PushBlocked {
    pub fn describe(&self) -> String {
        match self {
            Self::Detached => PullBlocked::Detached.describe(),
            Self::Conflicted(n) => PullBlocked::Conflicted(*n).describe(),
            Self::NotOrigin { remote } => PullBlocked::NotOrigin {
                remote: remote.clone(),
            }
            .describe(),
            Self::Nested { path } => format!(
                "{:?} is a git repository of its own: git would save only a link to it, not \
                 its files. Make it a submodule, or remove its .git, then push",
                text::plain(path.trim_end_matches('/'))
            ),
            Self::Behind { ahead: 0, behind } => format!(
                "the upstream has {} this branch doesn't: pull first (git pull --ff-only)",
                count(*behind as usize, "commit")
            ),
            Self::Behind { ahead, behind } => format!(
                "this branch and its upstream have diverged ({} here, {} there): merge or \
                 rebase with git, then push",
                count(*ahead as usize, "commit"),
                count(*behind as usize, "commit")
            ),
        }
    }
}

/// `1 thing`, `2 things`.
fn count(n: usize, thing: &str) -> String {
    if n == 1 {
        format!("1 {thing}")
    } else {
        format!("{n} {thing}s")
    }
}

impl RepoStatus {
    /// The branch for the terminal: `HEAD (detached)` when there is none.
    pub fn branch_display(&self) -> String {
        match &self.branch {
            Some(branch) => text::plain(branch),
            None => "HEAD (detached)".into(),
        }
    }

    /// Nothing to commit.
    pub fn is_clean(&self) -> bool {
        self.changes.is_empty()
    }

    /// Whether a push can go ahead: conflicts first, then a detached
    /// `HEAD`, then an upstream with commits this branch lacks. No upstream
    /// is fine: the push sets one.
    pub fn push_blocked(&self) -> Option<PushBlocked> {
        let conflicted = self
            .changes
            .iter()
            .filter(|c| c.kind == ChangeKind::Conflicted)
            .count();
        if conflicted > 0 {
            return Some(PushBlocked::Conflicted(conflicted));
        }
        if self.branch.is_none() {
            return Some(PushBlocked::Detached);
        }
        // git lists an untracked repository as its folder, with a `/`.
        if let Some(nested) = self
            .changes
            .iter()
            .find(|c| c.kind == ChangeKind::Untracked && c.path.ends_with('/'))
        {
            return Some(PushBlocked::Nested {
                path: nested.path.clone(),
            });
        }
        match &self.upstream {
            Some(u) if u.remote != ORIGIN => Some(PushBlocked::NotOrigin {
                remote: u.remote.clone(),
            }),
            Some(u) if !u.gone && u.behind > 0 => Some(PushBlocked::Behind {
                ahead: u.ahead,
                behind: u.behind,
            }),
            _ => None,
        }
    }

    /// Whether a fast-forward pull can go ahead, and if not, why. Changes
    /// not yet committed don't stop it: git refuses only if the pull would
    /// overwrite them, and says which.
    pub fn pull_blocked(&self) -> Option<PullBlocked> {
        let conflicted = self
            .changes
            .iter()
            .filter(|c| c.kind == ChangeKind::Conflicted)
            .count();
        if conflicted > 0 {
            return Some(PullBlocked::Conflicted(conflicted));
        }
        if self.branch.is_none() {
            return Some(PullBlocked::Detached);
        }
        match &self.upstream {
            None => Some(PullBlocked::NoUpstream),
            Some(u) if u.remote != ORIGIN => Some(PullBlocked::NotOrigin {
                remote: u.remote.clone(),
            }),
            Some(u) if u.gone => Some(PullBlocked::Gone {
                name: u.name.clone(),
            }),
            Some(u) if u.ahead > 0 && u.behind > 0 => Some(PullBlocked::Diverged {
                ahead: u.ahead,
                behind: u.behind,
            }),
            Some(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(
        branch: Option<&str>,
        upstream: Option<(u32, u32)>,
        changes: &[ChangeKind],
    ) -> RepoStatus {
        RepoStatus {
            branch: branch.map(str::to_owned),
            unborn: false,
            upstream: upstream.map(|(ahead, behind)| Upstream {
                name: "origin/main".into(),
                remote: ORIGIN.into(),
                gone: false,
                ahead,
                behind,
            }),
            changes: changes
                .iter()
                .enumerate()
                .map(|(i, kind)| Change {
                    path: format!("f{i}"),
                    kind: kind.clone(),
                    unstaged: true,
                })
                .collect(),
        }
    }

    #[test]
    fn what_stops_a_fast_forward_pull() {
        use ChangeKind::*;
        let main = Some("main");
        assert_eq!(status(main, Some((0, 0)), &[]).pull_blocked(), None);
        assert_eq!(
            status(main, Some((0, 3)), &[Modified]).pull_blocked(),
            None,
            "behind, with changes"
        );
        assert_eq!(
            status(main, Some((2, 0)), &[]).pull_blocked(),
            None,
            "ahead: nothing to pull"
        );
        assert_eq!(
            status(main, Some((2, 3)), &[]).pull_blocked(),
            Some(PullBlocked::Diverged {
                ahead: 2,
                behind: 3
            })
        );
        assert_eq!(
            status(main, None, &[]).pull_blocked(),
            Some(PullBlocked::NoUpstream)
        );
        assert_eq!(
            status(None, Some((0, 1)), &[]).pull_blocked(),
            Some(PullBlocked::Detached)
        );
        assert_eq!(
            status(main, Some((0, 1)), &[Conflicted, Modified, Conflicted]).pull_blocked(),
            Some(PullBlocked::Conflicted(2)),
            "a conflict first, whatever else"
        );
    }

    #[test]
    fn what_stops_a_push() {
        use ChangeKind::*;
        let main = Some("main");
        assert_eq!(status(main, Some((2, 0)), &[Modified]).push_blocked(), None);
        assert_eq!(
            status(main, None, &[Untracked]).push_blocked(),
            None,
            "no upstream: the push sets one"
        );
        assert_eq!(
            status(main, Some((0, 1)), &[]).push_blocked(),
            Some(PushBlocked::Behind {
                ahead: 0,
                behind: 1
            })
        );
        assert_eq!(
            status(None, None, &[Modified]).push_blocked(),
            Some(PushBlocked::Detached)
        );
        assert_eq!(
            status(None, Some((0, 1)), &[Modified, Conflicted]).push_blocked(),
            Some(PushBlocked::Conflicted(1)),
            "a conflict first, whatever else"
        );
    }

    #[test]
    fn an_upstream_outside_origin_blocks_both() {
        let mut s = status(Some("main"), Some((0, 0)), &[]);
        s.upstream.as_mut().unwrap().remote = "\u{1b}[2Jfork".into();
        let not = "\u{1b}[2Jfork".to_owned();
        assert_eq!(
            s.pull_blocked(),
            Some(PullBlocked::NotOrigin {
                remote: not.clone()
            })
        );
        assert_eq!(
            s.push_blocked(),
            Some(PushBlocked::NotOrigin { remote: not })
        );
        let said = s.push_blocked().unwrap().describe();
        assert!(
            said.starts_with("the branch follows the remote \"[2Jfork\""),
            "{said}"
        );
    }

    /// Review of #21, findings 4 and 8.
    #[test]
    fn a_gone_upstream_and_a_nested_repository() {
        let mut s = status(Some("main"), Some((0, 0)), &[]);
        s.upstream.as_mut().unwrap().gone = true;
        assert_eq!(
            s.pull_blocked(),
            Some(PullBlocked::Gone {
                name: "origin/main".into()
            })
        );
        assert_eq!(s.push_blocked(), None, "the push makes it again");
        s.upstream.as_mut().unwrap().remote = "fork".into();
        assert_eq!(
            s.push_blocked(),
            Some(PushBlocked::NotOrigin {
                remote: "fork".into()
            }),
            "gone, but still another remote's"
        );
        assert_eq!(
            s.pull_blocked(),
            Some(PullBlocked::NotOrigin {
                remote: "fork".into()
            })
        );

        let mut s = status(
            Some("main"),
            Some((0, 0)),
            &[ChangeKind::Untracked, ChangeKind::Untracked],
        );
        s.changes[1].path = "nvim/plugin/".into();
        let blocked = s.push_blocked().unwrap();
        assert_eq!(
            blocked,
            PushBlocked::Nested {
                path: "nvim/plugin/".into()
            }
        );
        assert!(
            blocked
                .describe()
                .starts_with("\"nvim/plugin\" is a git repository of its own")
        );
        s.changes[1].path = "nvim/plugin".into();
        assert_eq!(s.push_blocked(), None, "a file, untracked");
    }

    #[test]
    fn why_a_push_is_blocked_reads_well() {
        assert_eq!(
            PushBlocked::Behind {
                ahead: 0,
                behind: 1
            }
            .describe(),
            "the upstream has 1 commit this branch doesn't: pull first (git pull --ff-only)"
        );
        assert_eq!(
            PushBlocked::Behind {
                ahead: 2,
                behind: 1
            }
            .describe(),
            "this branch and its upstream have diverged (2 commits here, 1 commit there): merge \
             or rebase with git, then push"
        );
        assert!(PushBlocked::Detached.describe().contains("check one out"));
        assert!(PushBlocked::Conflicted(2).describe().starts_with("2 files"));
    }

    #[test]
    fn names_from_git_print_filtered() {
        let mut s = status(
            Some("ma\u{1b}[2Jin"),
            Some((0, 0)),
            &[ChangeKind::Untracked],
        );
        s.changes[0].path = "a\u{202e}b".into();
        assert_eq!(s.branch_display(), "ma[2Jin");
        assert_eq!(s.changes[0].display(), "ab");
        assert_eq!(s.changes[0].renamed_from_display(), None);
        s.upstream.as_mut().unwrap().name = "origin/\u{1b}]0;x".into();
        assert_eq!(s.upstream.as_ref().unwrap().display(), "origin/]0;x");
        s.changes[0].kind = ChangeKind::Renamed {
            from: "old\u{200b}name".into(),
        };
        assert_eq!(
            s.changes[0].renamed_from_display().as_deref(),
            Some("oldname")
        );
        assert!(!s.is_clean());
        s.branch = None;
        assert_eq!(s.branch_display(), "HEAD (detached)");
        assert!(RepoStatus::default().is_clean());
    }

    #[test]
    fn every_block_says_what_to_do() {
        for blocked in [
            PullBlocked::Detached,
            PullBlocked::NoUpstream,
            PullBlocked::Diverged {
                ahead: 1,
                behind: 2,
            },
            PullBlocked::Conflicted(3),
        ] {
            let text = blocked.describe();
            assert!(text.contains(':'), "{text}");
        }
        assert!(
            PullBlocked::Diverged {
                ahead: 1,
                behind: 2
            }
            .describe()
            .contains("(1 commit here, 2 commits there)")
        );
        assert!(
            PullBlocked::Conflicted(1)
                .describe()
                .starts_with("1 file left")
        );
    }
}
