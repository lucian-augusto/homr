//! The service against a fake git: a repository given as its status
//! (before and after a fetch), its remote and its files, recording every
//! command it is asked to run.

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::*;
use crate::domain::{
    Change, CommittedFile, ORIGIN, PullBlocked, PushBlocked, SecretKind, Upstream,
};

// --- Fake -------------------------------------------------------------------

#[derive(Default)]
struct FakeGit {
    repository: bool,
    remote: Option<String>,
    status: RepoStatus,
    /// What a fetch brings: `status` from then on.
    fetched: Option<RepoStatus>,
    files: BTreeMap<String, Vec<u8>>,
    /// Files the commits a push would send add or change, and their content.
    outgoing: Vec<CommittedFile>,
    committed: BTreeMap<(String, String), Vec<u8>>,
    /// The command that fails, and what git says.
    fails: Option<(&'static str, &'static str)>,
    /// A push would go somewhere other than where the fetch reads.
    pushes_elsewhere: bool,
    calls: Mutex<Vec<String>>,
    fetched_yet: Mutex<bool>,
}

impl FakeGit {
    fn call(&self, name: &'static str, detail: String) -> Result<(), SyncError> {
        self.calls.lock().unwrap().push(if detail.is_empty() {
            name.to_owned()
        } else {
            format!("{name} {detail}")
        });
        match self.fails {
            Some((action, said)) if action == name => Err(SyncError::git(action, said)),
            _ => Ok(()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// The commands that change something, or reach the network.
    fn actions(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|c| !["is_repository", "remote", "status", "outgoing"].contains(&c.as_str()))
            .filter(|c| !c.starts_with("read"))
            .collect()
    }
}

impl GitRepository for FakeGit {
    fn is_repository(&self) -> Result<bool, SyncError> {
        self.call("is_repository", String::new())?;
        Ok(self.repository)
    }

    fn init(&self) -> Result<(), SyncError> {
        self.call("init", String::new())
    }

    fn clone_remote(&self, url: &RemoteUrl) -> Result<(), SyncError> {
        self.call("clone", url.to_string())
    }

    fn remote(&self) -> Result<Option<String>, SyncError> {
        self.call("remote", String::new())?;
        Ok(self.remote.clone())
    }

    fn set_remote(&self, url: &RemoteUrl) -> Result<(), SyncError> {
        self.call("set_remote", url.to_string())
    }

    fn status(&self) -> Result<RepoStatus, SyncError> {
        self.call("status", String::new())?;
        Ok(match (&self.fetched, *self.fetched_yet.lock().unwrap()) {
            (Some(fetched), true) => fetched.clone(),
            _ => self.status.clone(),
        })
    }

    fn pushes_where_it_fetches(&self) -> Result<bool, SyncError> {
        Ok(!self.pushes_elsewhere)
    }

    fn fetch(&self) -> Result<(), SyncError> {
        self.call("fetch", String::new())?;
        *self.fetched_yet.lock().unwrap() = true;
        Ok(())
    }

    fn fast_forward(&self) -> Result<(), SyncError> {
        self.call("fast_forward", String::new())
    }

    fn read_start(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, SyncError> {
        self.call("read", format!("{path} {max}"))?;
        Ok(self.files.get(path).map(|c| c[..c.len().min(max)].to_vec()))
    }

    fn outgoing(&self) -> Result<Vec<CommittedFile>, SyncError> {
        self.call("outgoing", String::new())?;
        Ok(self.outgoing.clone())
    }

    fn read_committed(
        &self,
        files: &[CommittedFile],
        max: usize,
        each: &mut dyn FnMut(usize, &[u8]),
    ) -> Result<(), SyncError> {
        let named: Vec<String> = files
            .iter()
            .map(|f| format!("{}:{}", f.commit, f.path))
            .collect();
        self.call("read_committed", format!("{} {max}", named.join(",")))?;
        for (i, f) in files.iter().enumerate() {
            if let Some(c) = self.committed.get(&(f.commit.clone(), f.path.clone())) {
                each(i, &c[..c.len().min(max)]);
            }
        }
        Ok(())
    }

    fn stage(&self, paths: &[String]) -> Result<(), SyncError> {
        self.call("stage", paths.join(","))
    }

    fn commit(&self, message: &CommitMessage) -> Result<(), SyncError> {
        self.call("commit", message.as_str().to_owned())
    }

    fn push(&self, set_upstream: bool) -> Result<(), SyncError> {
        self.call(
            "push",
            if set_upstream { "--set-upstream" } else { "" }.to_owned(),
        )
    }
}

// --- Builders ---------------------------------------------------------------

fn on_main(upstream: Option<(u32, u32)>, changes: &[(&str, ChangeKind)]) -> RepoStatus {
    RepoStatus {
        branch: Some("main".into()),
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
            .map(|(path, kind)| Change {
                path: (*path).into(),
                kind: kind.clone(),
                unstaged: true,
            })
            .collect(),
    }
}

fn repo(status: RepoStatus) -> FakeGit {
    FakeGit {
        repository: true,
        remote: Some("git@github.com:me/dots.git".into()),
        status,
        ..FakeGit::default()
    }
}

fn service(git: FakeGit) -> (SyncService, Arc<FakeGit>) {
    let git = Arc::new(git);
    (SyncService::new(git.clone()), git)
}

fn url(s: &str) -> RemoteUrl {
    RemoteUrl::new(s).unwrap()
}

/// A GitHub token, built from pieces.
fn token() -> Vec<u8> {
    ["t = ", "gh", "p_", &"a".repeat(36)].concat().into_bytes()
}

fn push(allow: &[&str]) -> PushRequest {
    PushRequest {
        message: None,
        allow_secrets: allow.iter().map(|s| (*s).to_owned()).collect(),
    }
}

// --- init, clone, remote ---------------------------------------------------

#[test]
fn init_makes_a_repository_once() {
    let (s, git) = service(FakeGit::default());
    assert_eq!(s.init(), Ok(Initialized::Created));
    assert_eq!(git.actions(), ["init"]);

    let (s, git) = service(repo(RepoStatus::default()));
    assert_eq!(s.init(), Ok(Initialized::AlreadyThere));
    assert!(git.actions().is_empty());
}

#[test]
fn clone_only_where_there_is_no_repository() {
    let (s, git) = service(FakeGit::default());
    s.clone_remote(&url("https://github.com/me/dots")).unwrap();
    assert_eq!(git.actions(), ["clone https://github.com/me/dots"]);

    let (s, git) = service(repo(RepoStatus::default()));
    assert_eq!(
        s.clone_remote(&url("https://github.com/me/dots")),
        Err(SyncError::AlreadyARepository)
    );
    assert!(git.actions().is_empty());
}

#[test]
fn nothing_but_init_and_clone_runs_outside_a_repository() {
    let (s, git) = service(FakeGit::default());
    let not = Err(SyncError::NotARepository);
    assert_eq!(s.remote().map(drop), not);
    assert_eq!(s.set_remote(&url("https://github.com/me/dots")), not);
    assert_eq!(s.status().map(drop), not);
    assert_eq!(s.pull().map(drop), not);
    assert_eq!(s.push(&push(&[])).map(drop), not);
    assert!(git.calls().iter().all(|c| c == "is_repository"));
}

#[test]
fn the_remote_is_shown_filtered_and_redacted() {
    let mut git = repo(RepoStatus::default());
    git.remote = Some("https://me:hunter2@github.com/me/\u{1b}[2Jdots".into());
    let (s, _) = service(git);
    assert_eq!(
        s.remote().unwrap().as_deref(),
        Some("https://***@github.com/me/[2Jdots")
    );

    let mut git = repo(RepoStatus::default());
    git.remote = None;
    assert_eq!(service(git).0.remote(), Ok(None));
}

#[test]
fn set_remote_hands_the_url_to_git() {
    let (s, git) = service(repo(RepoStatus::default()));
    s.set_remote(&url("git@github.com:me/dots.git")).unwrap();
    assert_eq!(git.actions(), ["set_remote git@github.com:me/dots.git"]);
}

// --- pull ------------------------------------------------------------------

#[test]
fn a_pull_fast_forwards_by_what_the_fetch_brought() {
    let mut git = repo(on_main(Some((0, 0)), &[]));
    git.fetched = Some(on_main(Some((0, 3)), &[]));
    let (s, git) = service(git);
    assert_eq!(s.pull(), Ok(Pulled::FastForwarded { commits: 3 }));
    assert_eq!(git.actions(), ["fetch", "fast_forward"]);
}

#[test]
fn a_pull_with_nothing_new_changes_nothing() {
    let (s, git) = service(repo(on_main(Some((2, 0)), &[])));
    assert_eq!(s.pull(), Ok(Pulled::UpToDate));
    assert_eq!(git.actions(), ["fetch"]);
}

#[test]
fn what_blocks_a_pull_is_found_before_the_network() {
    let detached = RepoStatus {
        branch: None,
        ..on_main(Some((0, 0)), &[])
    };
    for (status, blocked) in [
        (on_main(None, &[]), PullBlocked::NoUpstream),
        (detached, PullBlocked::Detached),
        (
            on_main(Some((0, 1)), &[("a", ChangeKind::Conflicted)]),
            PullBlocked::Conflicted(1),
        ),
    ] {
        let (s, git) = service(repo(status));
        assert_eq!(s.pull(), Err(SyncError::PullBlocked(blocked)));
        assert!(git.actions().is_empty(), "{:?}", git.actions());
    }
}

#[test]
fn a_pull_that_diverges_after_the_fetch_stops_there() {
    let mut git = repo(on_main(Some((1, 0)), &[]));
    git.fetched = Some(on_main(Some((1, 2)), &[]));
    let (s, git) = service(git);
    assert_eq!(
        s.pull(),
        Err(SyncError::PullBlocked(PullBlocked::Diverged {
            ahead: 1,
            behind: 2
        }))
    );
    assert_eq!(git.actions(), ["fetch"]);
}

#[test]
fn git_failing_is_reported_filtered() {
    let mut git = repo(on_main(Some((0, 0)), &[]));
    git.fails = Some(("fetch", "fatal: \u{1b}[31mcould not read from remote\n"));
    let (s, _) = service(git);
    assert_eq!(
        s.pull().unwrap_err().to_string(),
        "git fetch failed: fatal: [31mcould not read from remote"
    );
}

// --- push ------------------------------------------------------------------

#[test]
fn a_push_commits_the_changes_and_pushes() {
    let mut git = repo(on_main(
        Some((0, 0)),
        &[
            ("kitty/kitty.conf", ChangeKind::Modified),
            ("zsh/.zshrc", ChangeKind::Untracked),
            ("old/gone", ChangeKind::Deleted),
            (
                "nvim/init.lua",
                ChangeKind::Renamed {
                    from: "nvim/init.vim".into(),
                },
            ),
        ],
    ));
    git.files
        .insert("kitty/kitty.conf".into(), b"font_size 12".to_vec());
    let (s, git) = service(git);
    let report = s.push(&push(&[])).unwrap();
    assert_eq!(
        report,
        PushReport {
            committed: 4,
            pushed: true,
            ..PushReport::default()
        }
    );
    assert_eq!(
        git.actions(),
        [
            "fetch",
            "stage kitty/kitty.conf,zsh/.zshrc,old/gone,nvim/init.lua",
            "commit Update dotfiles",
            "push",
        ]
    );
    // Content is read up to the scan's limit; a deleted file isn't read.
    let reads: Vec<String> = git
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("read "))
        .collect();
    assert_eq!(
        reads,
        [
            format!("read kitty/kitty.conf {MAX_SCAN}"),
            format!("read zsh/.zshrc {MAX_SCAN}"),
            format!("read nvim/init.lua {MAX_SCAN}"),
        ]
    );
}

#[test]
fn a_push_uses_the_message_given() {
    let (s, git) = service(repo(on_main(Some((0, 0)), &[("a", ChangeKind::Modified)])));
    let request = PushRequest {
        message: Some(CommitMessage::new("Tune kitty").unwrap()),
        allow_secrets: Vec::new(),
    };
    s.push(&request).unwrap();
    assert!(git.actions().contains(&"commit Tune kitty".to_owned()));
}

#[test]
fn a_secret_stops_the_push_before_anything_is_staged() {
    let mut git = repo(on_main(
        Some((0, 0)),
        &[
            ("ssh/.ssh/id_ed25519", ChangeKind::Untracked),
            ("gh/config.yml", ChangeKind::Modified),
            ("kitty/kitty.conf", ChangeKind::Modified),
        ],
    ));
    git.files.insert("gh/config.yml".into(), token());
    git.files
        .insert("kitty/kitty.conf".into(), b"font_size 12".to_vec());
    let (s, git) = service(git);
    let Err(SyncError::SecretsFound(found)) = s.push(&push(&[])) else {
        panic!("not stopped");
    };
    let found: Vec<(&str, SecretKind)> = found.iter().map(|f| (f.path.as_str(), f.kind)).collect();
    assert_eq!(found[0].0, "ssh/.ssh/id_ed25519");
    assert_eq!(found[1], ("gh/config.yml", SecretKind::GitHubToken));
    assert_eq!(found.len(), 2);
    assert_eq!(git.actions(), ["fetch"]);
    // A name is enough: the key's content isn't read.
    assert!(!git.calls().iter().any(|c| c.contains("id_ed25519 ")));
}

#[test]
fn allowed_secrets_go_through_and_unused_allowances_are_reported() {
    let mut git = repo(on_main(
        Some((0, 0)),
        &[("app/.env", ChangeKind::Untracked)],
    ));
    git.files.insert("app/.env".into(), b"DEBUG=1".to_vec());
    let (s, git) = service(git);
    let report = s.push(&push(&["app/.env", "app/.envv"])).unwrap();
    assert_eq!(report.let_through.len(), 1);
    assert_eq!(report.let_through[0].path, "app/.env");
    assert_eq!(report.unused_allowances, ["app/.envv"]);
    assert!(git.actions().contains(&"push".to_owned()));
}

#[test]
fn a_file_that_isnt_regular_is_not_read_as_content() {
    // `read_start` gives `None` for a link or a folder: nothing to scan.
    let (s, _) = service(repo(on_main(
        Some((0, 0)),
        &[("nvim/link", ChangeKind::TypeChanged)],
    )));
    assert_eq!(s.push(&push(&[])).map(|r| r.committed), Ok(1));
}

#[test]
fn a_push_with_nothing_new_runs_no_git_push() {
    let (s, git) = service(repo(on_main(Some((0, 0)), &[])));
    assert_eq!(s.push(&push(&[])), Ok(PushReport::default()));
    assert_eq!(git.actions(), ["fetch"]);
}

#[test]
fn commits_made_earlier_are_pushed() {
    let (s, git) = service(repo(on_main(Some((2, 0)), &[])));
    let report = s.push(&push(&[])).unwrap();
    assert!(report.pushed && report.committed == 0);
    assert_eq!(git.actions(), ["fetch", "push"]);
}

/// Review of #19, round 2, finding 1: a first push fetches too, so the
/// old remote's branches, pruned, don't hide old commits from the scan.
#[test]
fn a_first_push_fetches_then_sets_the_upstream() {
    let (s, git) = service(repo(on_main(None, &[])));
    let report = s.push(&push(&[])).unwrap();
    assert!(report.pushed && report.set_upstream);
    assert_eq!(git.actions(), ["fetch", "push --set-upstream"]);
    let calls = git.calls();
    let at = |c: &str| calls.iter().position(|x| x == c).unwrap();
    assert!(
        at("fetch") < at("outgoing"),
        "pruned before the scan: {calls:?}"
    );
}

#[test]
fn a_push_needs_a_remote() {
    let mut git = repo(on_main(None, &[("a", ChangeKind::Untracked)]));
    git.remote = None;
    let (s, git) = service(git);
    assert_eq!(s.push(&push(&[])), Err(SyncError::NoRemote));
    assert!(git.actions().is_empty());
}

#[test]
fn what_blocks_a_push_is_found_before_staging() {
    let detached = RepoStatus {
        branch: None,
        ..on_main(None, &[("a", ChangeKind::Modified)])
    };
    let mut behind = repo(on_main(Some((0, 0)), &[("a", ChangeKind::Modified)]));
    behind.fetched = Some(on_main(Some((1, 2)), &[("a", ChangeKind::Modified)]));
    for (git, blocked, actions) in [
        (repo(detached), PushBlocked::Detached, vec!["fetch"]),
        (
            repo(on_main(None, &[("a", ChangeKind::Conflicted)])),
            PushBlocked::Conflicted(1),
            vec!["fetch"],
        ),
        (
            behind,
            PushBlocked::Behind {
                ahead: 1,
                behind: 2,
            },
            vec!["fetch"],
        ),
    ] {
        let (s, git) = service(git);
        assert_eq!(s.push(&push(&[])), Err(SyncError::PushBlocked(blocked)));
        assert_eq!(git.actions(), actions);
    }
}

#[test]
fn a_failed_commit_pushes_nothing() {
    let mut git = repo(on_main(Some((0, 0)), &[("a", ChangeKind::Modified)]));
    git.fails = Some(("commit", "Author identity unknown"));
    let (s, git) = service(git);
    assert!(matches!(
        s.push(&push(&[])),
        Err(SyncError::Git {
            action: "commit",
            ..
        })
    ));
    assert!(!git.actions().contains(&"push".to_owned()));
}

// --- Review of #19 ----------------------------------------------------------

fn committed(commit: &str, path: &str) -> CommittedFile {
    CommittedFile {
        commit: commit.into(),
        path: path.into(),
        blob: Some(format!("blob-of-{commit}-{path}")),
    }
}

/// Finding 1: a secret already committed, but not yet pushed, stops the
/// push too.
#[test]
fn a_secret_in_an_outgoing_commit_stops_the_push() {
    let mut git = repo(on_main(Some((2, 0)), &[]));
    git.outgoing = vec![
        committed("c1", "gh/config.yml"),
        committed("c2", "ssh/.ssh/id_rsa"),
        committed("c2", "kitty/kitty.conf"),
    ];
    git.committed
        .insert(("c1".into(), "gh/config.yml".into()), token());
    git.committed.insert(
        ("c2".into(), "kitty/kitty.conf".into()),
        b"font_size 12".to_vec(),
    );
    let (s, git) = service(git);
    let Err(SyncError::SecretsFound(found)) = s.push(&push(&[])) else {
        panic!("not stopped");
    };
    let found: Vec<(&str, Option<&str>)> = found
        .iter()
        .map(|f| (f.path.as_str(), f.commit.as_deref()))
        .collect();
    assert_eq!(
        found,
        [
            ("gh/config.yml", Some("c1")),
            ("ssh/.ssh/id_rsa", Some("c2"))
        ]
    );
    assert_eq!(git.actions(), ["fetch"]);
    assert!(git.calls().contains(&format!(
        "read_committed c1:gh/config.yml,c2:kitty/kitty.conf {MAX_SCAN}"
    )));
    assert!(
        !git.calls().iter().any(|c| c.contains("id_rsa ")),
        "a name is enough"
    );
}

#[test]
fn an_allowed_committed_secret_goes_through() {
    let mut git = repo(on_main(Some((1, 0)), &[]));
    git.outgoing = vec![committed("c1", "app/.env")];
    let (s, git) = service(git);
    let report = s.push(&push(&["app/.env"])).unwrap();
    assert_eq!(report.let_through[0].commit.as_deref(), Some("c1"));
    assert_eq!(git.actions(), ["fetch", "push"]);
}

/// Finding 2: what git staged itself (`git mv`, `git rm`, `git rm
/// --cached`) is committed as it is; only what has an unstaged part is
/// staged, so git isn't handed a path it no longer has.
#[test]
fn only_changes_with_an_unstaged_part_are_staged() {
    let mut status = on_main(
        Some((0, 0)),
        &[
            ("b", ChangeKind::Renamed { from: "a".into() }),
            ("gone", ChangeKind::Deleted),
            ("app/.env", ChangeKind::Deleted),
            ("edited", ChangeKind::Modified),
            ("new", ChangeKind::Untracked),
        ],
    );
    for c in &mut status.changes[..3] {
        c.unstaged = false;
    }
    let (s, git) = service(repo(status));
    assert_eq!(s.push(&push(&[])).map(|r| r.committed), Ok(5));
    assert_eq!(
        git.actions(),
        [
            "fetch",
            "stage edited,new",
            "commit Update dotfiles",
            "push"
        ]
    );

    let mut status = on_main(Some((0, 0)), &[("gone", ChangeKind::Deleted)]);
    status.changes[0].unstaged = false;
    let (s, git) = service(repo(status));
    s.push(&push(&[])).unwrap();
    assert_eq!(
        git.actions(),
        ["fetch", "commit Update dotfiles", "push"],
        "nothing to stage"
    );
}

/// Finding 3: after `homr remote <new>`, the old upstream is gone once the
/// fetch prunes it: the push sets the upstream again, and sends the branch.
#[test]
fn an_upstream_gone_after_the_fetch_is_pushed_to_again() {
    let mut git = repo(on_main(Some((0, 0)), &[]));
    let mut fetched = on_main(Some((0, 0)), &[]);
    fetched.upstream.as_mut().unwrap().gone = true;
    git.fetched = Some(fetched);
    git.outgoing = vec![committed("c1", "kitty/kitty.conf")];
    let (s, git) = service(git);
    let report = s.push(&push(&[])).unwrap();
    assert!(
        report.pushed && !report.set_upstream,
        "to the upstream's branch"
    );
    assert_eq!(git.actions(), ["fetch", "push"]);
    assert!(git.calls().contains(&"outgoing".to_owned()));
}

/// Review of #21, finding 4: a gone upstream on `origin` is pushed to
/// again, even with nothing new: the push makes it.
#[test]
fn a_gone_upstream_is_pushed_to_again() {
    let mut status = on_main(Some((0, 0)), &[]);
    status.upstream.as_mut().unwrap().gone = true;
    let (s, git) = service(repo(status));
    let report = s.push(&push(&[])).unwrap();
    assert!(report.pushed && !report.set_upstream, "{report:?}");
    assert_eq!(git.actions(), ["fetch", "push"]);
}

/// Review of #21, round 3: an empty clone with nothing to commit has
/// nothing to push yet, though its upstream isn't on the remote.
#[test]
fn nothing_is_pushed_before_the_first_commit() {
    let mut status = on_main(Some((0, 0)), &[]);
    status.unborn = true;
    status.upstream.as_mut().unwrap().gone = true;
    let (s, git) = service(repo(status.clone()));
    let report = s.push(&push(&[])).unwrap();
    assert!(!report.pushed, "{report:?}");
    assert_eq!(git.actions(), ["fetch"]);

    status.upstream = None;
    let (s, git) = service(repo(status));
    assert!(!s.push(&push(&[])).unwrap().pushed, "nor a first push");
    assert_eq!(git.actions(), ["fetch"]);

    let mut status = on_main(Some((0, 0)), &[("first", ChangeKind::Untracked)]);
    status.unborn = true;
    let (s, _) = service(repo(status));
    let report = s.push(&push(&[])).unwrap();
    assert!(
        report.pushed && report.committed == 1,
        "the first commit is"
    );
}

/// Review of #21, round 4, finding 1: a push that would go somewhere the
/// fetch didn't read stops before anything, the fetch included.
#[test]
fn a_push_elsewhere_than_the_fetch_stops_first() {
    let mut git = repo(on_main(Some((1, 0)), &[("a", ChangeKind::Modified)]));
    git.pushes_elsewhere = true;
    let (s, git) = service(git);
    assert_eq!(s.push(&push(&[])), Err(SyncError::SeparatePushUrl));
    assert!(git.actions().is_empty(), "{:?}", git.actions());
}
