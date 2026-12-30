//! The git command line, and the service on it, against real git: local
//! repositories and bare "remotes" in a temporary folder, with a git
//! configuration of their own.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use homr_sync::adapter::git_cli::GitCli;
use homr_sync::application::SyncService;
use homr_sync::domain::{
    ChangeKind, CommitMessage, Initialized, PullBlocked, Pulled, PushBlocked, PushRequest,
    RemoteUrl, SyncError,
};
use homr_sync::port::inbound::SyncRepository;
use homr_sync::port::outbound::GitRepository;
use tempfile::TempDir;

/// A folder of repositories, and the environment git runs with there.
struct Lab {
    dir: TempDir,
    env: Vec<(OsString, OsString)>,
}

impl Lab {
    fn new() -> Self {
        Self::with_config("")
    }

    /// With more of git's configuration (`extra`, as in a config file).
    fn with_config(extra: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("gitconfig");
        fs::write(
            &config,
            format!(
                "[user]\n\tname = Tester\n\temail = t@example.com\n\
                 [init]\n\tdefaultBranch = main\n[advice]\n\tdetachedHead = false\n\
                 [protocol \"file\"]\n\tallow = always\n{extra}"
            ),
        )
        .unwrap();
        let mut env: Vec<(OsString, OsString)> = vec![
            ("HOME".into(), dir.path().into()),
            ("GIT_CONFIG_GLOBAL".into(), config.into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ];
        if let Some(path) = std::env::var_os("PATH") {
            env.push(("PATH".into(), path));
        }
        Self { dir, env }
    }

    fn path(&self, name: &str) -> PathBuf {
        // Canonical: macOS's temporary folder is behind a link.
        self.dir.path().canonicalize().unwrap().join(name)
    }

    /// Plain git, for setting the scene; panics if it fails.
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .env_clear()
            .envs(self.env.iter().cloned())
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn bare(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(&path).unwrap();
        self.git(&path, &["init", "--bare", "-q"]);
        path
    }

    /// The environment with a `git` first on `PATH` that does `action`
    /// (shell) when one of its arguments is `trigger`, then runs real git.
    fn fake_git(&self, trigger: &str, action: &str) -> Vec<(OsString, OsString)> {
        let real = Command::new("sh")
            .args(["-c", "command -v git"])
            .env_clear()
            .envs(self.env.iter().cloned())
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap().trim().to_owned();
        let bin = self.path("fake-bin");
        fs::create_dir_all(&bin).unwrap();
        let script = bin.join("git");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = '{trigger}' ]; then {action}; fi\n\
                 done\nexec '{real}' \"$@\"\n"
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        // A process forked while the script was open for writing holds it
        // until it execs: running it then fails with "Text file busy"
        // (ETXTBSY, Linux). Once it runs, no such process is left.
        for _ in 0..100 {
            match Command::new(&script).arg("--version").output() {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                _ => break,
            }
        }
        let mut env = self.env.clone();
        for (k, v) in &mut env {
            if k == "PATH" {
                let mut path = bin.clone().into_os_string();
                path.push(":");
                path.push(&*v);
                *v = path;
            }
        }
        env
    }

    fn cli(&self, repo: &Path) -> GitCli {
        GitCli::new(repo.to_owned(), self.env.clone())
    }

    fn service(&self, repo: &Path) -> SyncService {
        SyncService::new(Arc::new(self.cli(repo)))
    }

    /// A repository with one commit (`a` and `b`), pushed to a bare
    /// `origin` it follows.
    fn synced(&self) -> (PathBuf, PathBuf, SyncService) {
        let origin = self.bare("origin.git");
        let repo = self.path("dots");
        let s = self.service(&repo);
        s.init().unwrap();
        write(&repo, "a", "one");
        write(&repo, "b", "two");
        s.set_remote(&url(&origin)).unwrap();
        s.push(&PushRequest::default()).unwrap();
        (repo, origin, s)
    }

    /// The files of the branch `main` in a bare repository.
    fn files_in(&self, bare: &Path) -> Vec<String> {
        let mut files: Vec<String> = self
            .git(bare, &["ls-tree", "-r", "--name-only", "main"])
            .lines()
            .map(str::to_owned)
            .collect();
        files.sort();
        files
    }
}

fn write(repo: &Path, path: &str, content: &str) {
    let full = repo.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, content).unwrap();
}

fn url(path: &Path) -> RemoteUrl {
    RemoteUrl::new(path.to_str().unwrap()).unwrap()
}

fn token() -> String {
    ["gh", "p_", &"a".repeat(36)].concat()
}

// --- init, clone, remote ---------------------------------------------------

#[test]
fn init_makes_the_folder_a_repository() {
    let lab = Lab::new();
    let repo = lab.path("dots");
    let s = lab.service(&repo);
    assert!(!lab.cli(&repo).is_repository().unwrap(), "missing");
    assert_eq!(s.init(), Ok(Initialized::Created));
    assert!(lab.cli(&repo).is_repository().unwrap());
    assert_eq!(s.init(), Ok(Initialized::AlreadyThere));
    assert_eq!(
        lab.git(&repo, &["symbolic-ref", "--short", "HEAD"]).trim(),
        "main"
    );

    // A folder inside a repository isn't one.
    fs::create_dir(repo.join("inner")).unwrap();
    assert!(!lab.cli(&repo.join("inner")).is_repository().unwrap());
}

#[test]
fn clone_takes_the_remote_and_refuses_a_full_folder() {
    let lab = Lab::new();
    let (_, origin, _) = lab.synced();
    let copy = lab.path("copy");
    let s = lab.service(&copy);
    s.clone_remote(&url(&origin)).unwrap();
    assert_eq!(fs::read_to_string(copy.join("a")).unwrap(), "one");
    assert_eq!(
        s.remote().unwrap().as_deref(),
        Some(origin.to_str().unwrap())
    );

    let full = lab.path("full");
    write(&full, "x", "x");
    let e = lab.service(&full).clone_remote(&url(&origin)).unwrap_err();
    assert!(
        matches!(&e, SyncError::Git { action: "clone", detail } if detail.contains("not an empty directory")),
        "{e}"
    );
}

#[test]
fn the_remote_is_added_then_changed() {
    let lab = Lab::new();
    let repo = lab.path("dots");
    let s = lab.service(&repo);
    s.init().unwrap();
    assert_eq!(s.remote(), Ok(None));
    s.set_remote(&url(&lab.path("one.git"))).unwrap();
    s.set_remote(&url(&lab.path("two.git"))).unwrap();
    assert_eq!(
        s.remote().unwrap(),
        Some(lab.path("two.git").to_str().unwrap().to_owned())
    );
}

// --- status ----------------------------------------------------------------

#[test]
fn status_reads_every_kind_of_change() {
    let lab = Lab::new();
    let (repo, _, s) = lab.synced();
    for f in ["c", "d", "e", "f"] {
        write(&repo, f, f);
    }
    lab.git(&repo, &["add", "."]);
    lab.git(&repo, &["commit", "-qm", "more"]);
    write(&repo, "a", "edited");
    write(&repo, "new", "x");
    lab.git(&repo, &["add", "new"]);
    fs::remove_file(repo.join("b")).unwrap();
    lab.git(&repo, &["mv", "c", "c2"]);
    lab.git(&repo, &["rm", "-q", "d"]);
    fs::remove_file(repo.join("e")).unwrap();
    std::os::unix::fs::symlink("a", repo.join("e")).unwrap();
    write(&repo, "dir/untracked", "x");

    let status = s.status().unwrap();
    assert_eq!(status.branch.as_deref(), Some("main"));
    let u = status.upstream.as_ref().unwrap();
    assert_eq!(
        (u.name.as_str(), u.remote.as_str(), u.ahead, u.behind),
        ("origin/main", "origin", 1, 0)
    );
    let mut got: Vec<(String, ChangeKind, bool)> = status
        .changes
        .into_iter()
        .map(|c| (c.path, c.kind, c.unstaged))
        .collect();
    got.sort_by(|x, y| x.0.cmp(&y.0));
    use ChangeKind::*;
    assert_eq!(
        got,
        [
            ("a".into(), Modified, true),
            ("b".into(), Deleted, true),
            ("c2".into(), Renamed { from: "c".into() }, false),
            ("d".into(), Deleted, false),
            ("dir/untracked".into(), Untracked, true),
            ("e".into(), TypeChanged, true),
            ("new".into(), Added, false),
        ]
    );
}

#[test]
fn a_detached_head_and_a_conflict_block_a_pull() {
    let lab = Lab::new();
    let (repo, _, s) = lab.synced();
    lab.git(&repo, &["checkout", "-q", "--detach"]);
    assert_eq!(s.pull(), Err(SyncError::PullBlocked(PullBlocked::Detached)));
    lab.git(&repo, &["checkout", "-q", "main"]);

    lab.git(&repo, &["checkout", "-q", "-b", "side"]);
    write(&repo, "a", "side");
    lab.git(&repo, &["commit", "-qam", "side"]);
    lab.git(&repo, &["checkout", "-q", "main"]);
    write(&repo, "a", "main");
    lab.git(&repo, &["commit", "-qam", "main"]);
    let _ = Command::new("git")
        .env_clear()
        .envs(lab.env.iter().cloned())
        .args(["-C", repo.to_str().unwrap(), "merge", "-q", "side"])
        .output();
    assert_eq!(
        s.pull(),
        Err(SyncError::PullBlocked(PullBlocked::Conflicted(1)))
    );
}

// --- pull ------------------------------------------------------------------

#[test]
fn a_pull_fast_forwards_and_stops_where_the_branches_diverged() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    let other = lab.path("other");
    lab.service(&other).clone_remote(&url(&origin)).unwrap();
    write(&other, "c", "from the other machine");
    lab.service(&other).push(&PushRequest::default()).unwrap();

    assert_eq!(s.pull(), Ok(Pulled::FastForwarded { commits: 1 }));
    assert_eq!(
        fs::read_to_string(repo.join("c")).unwrap(),
        "from the other machine"
    );
    assert_eq!(s.pull(), Ok(Pulled::UpToDate));

    write(&other, "d", "there");
    lab.service(&other).push(&PushRequest::default()).unwrap();
    write(&repo, "e", "here");
    lab.git(&repo, &["add", "e"]);
    lab.git(&repo, &["commit", "-qm", "here"]);
    assert_eq!(
        s.pull(),
        Err(SyncError::PullBlocked(PullBlocked::Diverged {
            ahead: 1,
            behind: 1
        }))
    );
    assert_eq!(
        s.push(&PushRequest::default()),
        Err(SyncError::PushBlocked(PushBlocked::Behind {
            ahead: 1,
            behind: 1
        }))
    );
}

#[test]
fn an_upstream_outside_origin_blocks_both() {
    let lab = Lab::new();
    let (repo, _, s) = lab.synced();
    let fork = lab.bare("fork.git");
    lab.git(&repo, &["remote", "add", "fork", fork.to_str().unwrap()]);
    lab.git(&repo, &["push", "-q", "-u", "fork", "main"]);
    let not = || "fork".to_owned();
    assert_eq!(
        s.pull(),
        Err(SyncError::PullBlocked(PullBlocked::NotOrigin {
            remote: not()
        }))
    );
    assert_eq!(
        s.push(&PushRequest::default()),
        Err(SyncError::PushBlocked(PushBlocked::NotOrigin {
            remote: not()
        }))
    );
}

// --- push ------------------------------------------------------------------

#[test]
fn a_push_commits_with_the_message_and_sends_it() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    write(&repo, "kitty/kitty.conf", "font_size 12");
    let request = PushRequest {
        message: Some(CommitMessage::new("Tune kitty\n\n# kept, not a comment").unwrap()),
        allow_secrets: Vec::new(),
    };
    let report = s.push(&request).unwrap();
    assert!(report.pushed && report.committed == 1 && !report.set_upstream);
    assert_eq!(
        lab.git(&origin, &["log", "-1", "--format=%B", "main"])
            .trim_end(),
        "Tune kitty\n\n# kept, not a comment"
    );
    assert_eq!(lab.files_in(&origin), ["a", "b", "kitty/kitty.conf"]);
}

/// Review of #19: what git staged itself is committed as it is.
#[test]
fn a_push_after_git_mv_git_rm_and_rm_cached() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    write(&repo, "c", "x");
    write(&repo, "app/.env.example", "x");
    s.push(&PushRequest::default()).unwrap();

    lab.git(&repo, &["mv", "a", "a2"]);
    lab.git(&repo, &["rm", "-q", "b"]);
    lab.git(&repo, &["rm", "-q", "--cached", "c"]);
    write(&repo, ".gitignore", "c\n");
    let report = s.push(&PushRequest::default()).unwrap();
    assert!(report.pushed, "{report:?}");
    assert_eq!(
        lab.files_in(&origin),
        [".gitignore", "a2", "app/.env.example"]
    );
}

/// Review of #19: switching remotes, the branch following one.
#[test]
fn after_switching_remotes_the_new_one_gets_everything() {
    let lab = Lab::new();
    let (_, _, s) = lab.synced();
    let new = lab.bare("new.git");
    s.set_remote(&url(&new)).unwrap();
    let report = s.push(&PushRequest::default()).unwrap();
    // The old upstream is gone once pruned: the push makes it again there.
    assert!(report.pushed && !report.set_upstream, "{report:?}");
    assert_eq!(lab.files_in(&new), ["a", "b"]);
}

/// Review of #19, round 2: a branch without an upstream, switched to a new
/// remote, sends the old history too: it is scanned.
#[test]
fn an_old_committed_token_stops_a_push_to_a_new_remote() {
    let lab = Lab::new();
    let origin = lab.bare("old.git");
    let repo = lab.path("dots");
    let s = lab.service(&repo);
    s.init().unwrap();
    s.set_remote(&url(&origin)).unwrap();
    write(&repo, "gh/config.yml", &format!("token: {}", token()));
    s.push(&PushRequest {
        message: None,
        allow_secrets: vec!["gh/config.yml".into()],
    })
    .unwrap();
    lab.git(&repo, &["checkout", "-q", "-b", "laptop"]);
    let new = lab.bare("new.git");
    s.set_remote(&url(&new)).unwrap();

    let Err(SyncError::SecretsFound(found)) = s.push(&PushRequest::default()) else {
        panic!("not stopped");
    };
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "gh/config.yml");
    assert!(found[0].commit.is_some());
    assert!(lab.git(&new, &["branch"]).is_empty(), "nothing pushed");
}

#[test]
fn a_secret_in_a_merge_resolution_is_found() {
    let lab = Lab::new();
    let (repo, _, s) = lab.synced();
    lab.git(&repo, &["checkout", "-q", "-b", "side"]);
    write(&repo, "s", "side");
    lab.git(&repo, &["add", "s"]);
    lab.git(&repo, &["commit", "-qm", "side"]);
    lab.git(&repo, &["checkout", "-q", "main"]);
    lab.git(&repo, &["merge", "-q", "--no-ff", "--no-commit", "side"]);
    write(&repo, "resolved", &token());
    lab.git(&repo, &["add", "resolved"]);
    lab.git(&repo, &["commit", "-qm", "merge"]);

    let Err(SyncError::SecretsFound(found)) = s.push(&PushRequest::default()) else {
        panic!("not stopped");
    };
    let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["resolved"]);
}

#[test]
fn committed_files_are_read_as_committed_links_not_at_all() {
    let lab = Lab::new();
    let (repo, _, _) = lab.synced();
    write(&repo, "big", &"x".repeat(100_000));
    std::os::unix::fs::symlink("a", repo.join("link")).unwrap();
    lab.git(&repo, &["mv", "a", "renamed"]);
    lab.git(&repo, &["add", "."]);
    lab.git(&repo, &["commit", "-qm", "c"]);
    write(&repo, "big", "changed since");

    let git = lab.cli(&repo);
    let mut files = git.outgoing().unwrap();
    files.sort_by(|x, y| x.path.cmp(&y.path));
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["big", "link", "renamed"], "a rename as an addition");
    let mut read = vec![None; files.len()];
    git.read_committed(&files, 10, &mut |i, start| read[i] = Some(start.to_vec()))
        .unwrap();
    assert_eq!(
        read[0].as_deref(),
        Some(&b"xxxxxxxxxx"[..]),
        "as committed, cut"
    );
    assert_eq!(read[1], None, "a link has no content");
    assert_eq!(read[2].as_deref(), Some(&b"one"[..]));
}

#[test]
fn a_first_push_before_any_commit_scans_nothing_old() {
    let lab = Lab::new();
    let repo = lab.path("dots");
    let s = lab.service(&repo);
    s.init().unwrap();
    assert_eq!(lab.cli(&repo).outgoing(), Ok(Vec::new()), "no commit yet");
}

// --- the environment --------------------------------------------------------

#[test]
fn git_s_redirecting_variables_are_ignored() {
    let mut lab = Lab::new();
    let (repo, _, _) = lab.synced();
    let elsewhere = lab.path("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    lab.git(&elsewhere, &["init", "-q"]);
    lab.env
        .push(("GIT_DIR".into(), elsewhere.join(".git").into()));
    lab.env
        .push(("GIT_WORK_TREE".into(), elsewhere.clone().into()));
    write(&repo, "mine", "x");
    let status = lab.service(&repo).status().unwrap();
    assert_eq!(status.changes.len(), 1, "{status:?}");
    assert_eq!(status.changes[0].path, "mine");
}

#[cfg(target_os = "linux")]
#[test]
fn a_file_name_that_isnt_utf8_stops_the_push() {
    use homr_sync::domain::BadName;
    use std::os::unix::ffi::OsStrExt;
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    let bad = std::ffi::OsStr::from_bytes(b"caf\xe9");
    fs::write(repo.join(bad), "x").unwrap();
    let e = s.push(&PushRequest::default()).unwrap_err();
    assert!(
        matches!(
            e,
            SyncError::NotUtf8 {
                name: BadName::File,
                ..
            }
        ),
        "{e}"
    );

    // Committed, then renamed in a new commit: the first still holds the
    // name, and would be pushed, so the advice is to rewrite it.
    lab.git(&repo, &["add", "."]);
    lab.git(&repo, &["commit", "-qm", "bad name"]);
    let out = Command::new("git")
        .env_clear()
        .envs(lab.env.iter().cloned())
        .arg("-C")
        .arg(&repo)
        .arg("mv")
        .arg(bad)
        .arg("cafe")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    lab.git(&repo, &["commit", "-qm", "rename"]);
    let e = s.push(&PushRequest::default()).unwrap_err();
    assert!(
        matches!(
            e,
            SyncError::NotUtf8 {
                name: BadName::Committed { .. },
                ..
            }
        ),
        "{e}"
    );

    // Both commits made one: the name is gone from what is pushed.
    lab.git(&repo, &["reset", "-q", "--soft", "origin/main"]);
    lab.git(&repo, &["commit", "-qm", "cafe"]);
    let report = s.push(&PushRequest::default()).unwrap();
    assert!(report.pushed, "{report:?}");
    assert_eq!(lab.files_in(&origin), ["a", "b", "cafe"]);
}

/// Pushes always go to `origin`, to the branch the upstream names there,
/// not to one named like the local branch.
#[test]
fn a_push_goes_to_the_upstream_s_branch() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    lab.git(
        &repo,
        &["checkout", "-q", "-b", "laptop", "--track", "origin/main"],
    );
    write(&repo, "c", "from the laptop branch");
    let report = s.push(&PushRequest::default()).unwrap();
    assert!(report.pushed && !report.set_upstream, "{report:?}");
    assert_eq!(lab.files_in(&origin), ["a", "b", "c"]);
    assert_eq!(
        lab.git(&origin, &["branch", "--format=%(refname:short)"])
            .trim(),
        "main"
    );
}

/// A link is committed as a link: what it points at isn't read.
#[test]
fn a_link_s_target_is_not_scanned() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    let outside = lab.path("outside-token");
    fs::write(&outside, token()).unwrap();
    std::os::unix::fs::symlink(&outside, repo.join("link")).unwrap();
    assert!(s.push(&PushRequest::default()).unwrap().pushed);
    assert_eq!(lab.files_in(&origin), ["a", "b", "link"]);
}

// --- Review of #21 ------------------------------------------------------------

/// Finding 1: `submodule.recurse` doesn't make the push send a
/// submodule's commits, which nobody scanned.
#[test]
fn a_push_never_pushes_submodules() {
    let lab = Lab::with_config("[submodule]\n\trecurse = true\n");
    let sub_remote = lab.bare("sub.git");
    let sub = lab.path("sub");
    fs::create_dir(&sub).unwrap();
    lab.git(&sub, &["init", "-q"]);
    write(&sub, "s", "s");
    lab.git(&sub, &["add", "s"]);
    lab.git(&sub, &["commit", "-qm", "s"]);
    lab.git(&sub, &["push", "-q", sub_remote.to_str().unwrap(), "main"]);

    let (repo, _, s) = lab.synced();
    lab.git(
        &repo,
        &[
            "submodule",
            "-q",
            "add",
            sub_remote.to_str().unwrap(),
            "plugin",
        ],
    );
    lab.git(&repo, &["commit", "-qm", "add plugin"]);
    s.push(&PushRequest::default()).unwrap();
    let inner = repo.join("plugin");
    write(&inner, "t", "a new commit in the submodule");
    lab.git(&inner, &["add", "t"]);
    lab.git(&inner, &["commit", "-qm", "t"]);
    let before = lab.git(&sub_remote, &["rev-parse", "main"]);
    s.push(&PushRequest::default()).unwrap();
    assert_eq!(lab.git(&sub_remote, &["rev-parse", "main"]), before);
}

/// Finding 2: an empty list stages nothing, not everything.
#[test]
fn staging_nothing_stages_nothing() {
    let lab = Lab::new();
    let (repo, _, _) = lab.synced();
    write(&repo, "created-during-the-scan", "x");
    lab.cli(&repo).stage(&[]).unwrap();
    assert!(
        lab.git(&repo, &["diff", "--cached", "--name-only"])
            .is_empty()
    );
}

/// Finding 3: a replacement can't hide a commit from the scan.
#[test]
fn a_replaced_commit_is_scanned_as_it_is() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    write(&repo, "gh/config.yml", &token());
    lab.git(&repo, &["add", "."]);
    lab.git(&repo, &["commit", "-qm", "bad"]);
    let bad = lab.git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    lab.git(&repo, &["rm", "-q", "--cached", "gh/config.yml"]);
    write(&repo, "clean", "x");
    lab.git(&repo, &["add", "clean"]);
    lab.git(&repo, &["commit", "-q", "--amend", "-m", "clean"]);
    let clean = lab.git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    lab.git(&repo, &["reset", "-q", "--hard", &bad]);
    lab.git(&repo, &["replace", &bad, &clean]);
    // Working tree and index as the replacement has them: only the commit
    // holds the token.
    lab.git(&repo, &["reset", "-q", "--hard"]);
    assert!(matches!(
        s.push(&PushRequest::default()),
        Err(SyncError::SecretsFound(_))
    ));
    assert_eq!(lab.files_in(&origin), ["a", "b"], "nothing sent");
}

/// Finding 4: a gone upstream on another remote still blocks; one on
/// `origin` is made again.
#[test]
fn a_gone_upstream_keeps_its_remote() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    let fork = lab.bare("fork.git");
    lab.git(&repo, &["remote", "add", "fork", fork.to_str().unwrap()]);
    lab.git(&repo, &["checkout", "-q", "-b", "laptop"]);
    lab.git(&repo, &["push", "-q", "-u", "fork", "laptop"]);
    lab.git(&fork, &["branch", "-q", "-D", "laptop"]);
    lab.git(&repo, &["fetch", "-q", "--prune", "fork"]);
    let u = s.status().unwrap().upstream.unwrap();
    assert!(u.gone && u.remote == "fork", "{u:?}");
    assert_eq!(
        s.push(&PushRequest::default()),
        Err(SyncError::PushBlocked(PushBlocked::NotOrigin {
            remote: "fork".into()
        }))
    );

    lab.git(&repo, &["checkout", "-q", "main"]);
    lab.git(&origin, &["branch", "-q", "-m", "main", "renamed"]);
    assert_eq!(
        s.pull(),
        Err(SyncError::PullBlocked(PullBlocked::Gone {
            name: "origin/main".into()
        }))
    );
    let report = s.push(&PushRequest::default()).unwrap();
    assert!(report.pushed && !report.set_upstream, "{report:?}");
    assert_eq!(lab.files_in(&origin), ["a", "b"], "main made again");
}

/// Finding 5: a blob several files share is handed to each of them.
#[test]
fn a_shared_blob_reaches_every_file_that_holds_it() {
    let lab = Lab::new();
    let (repo, _, _) = lab.synced();
    write(&repo, "one", "same");
    write(&repo, "two", "same");
    lab.git(&repo, &["add", "."]);
    lab.git(&repo, &["commit", "-qm", "twins"]);
    let git = lab.cli(&repo);
    let files = git.outgoing().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].blob, files[1].blob);
    let mut got = Vec::new();
    git.read_committed(&files, 100, &mut |i, start| got.push((i, start.to_vec())))
        .unwrap();
    got.sort();
    assert_eq!(got, [(0, b"same".to_vec()), (1, b"same".to_vec())]);
}

/// Optional: a blob git can't find is an error, not a file skipped.
#[test]
fn a_missing_blob_is_an_error() {
    let lab = Lab::new();
    let (repo, _, _) = lab.synced();
    let missing = homr_sync::domain::CommittedFile {
        commit: "c".into(),
        path: "gone".into(),
        blob: Some("1".repeat(40)),
    };
    let e = lab
        .cli(&repo)
        .read_committed(&[missing], 10, &mut |_, _| {})
        .unwrap_err()
        .to_string();
    assert!(
        e.starts_with("git cat-file failed: git can't read the blob"),
        "{e}"
    );
}

/// Review round 2, optional: a blob git can't unpack is named with git's
/// reason, which it gives on stderr only.
#[test]
fn a_corrupt_blob_is_an_error_with_git_s_reason() {
    let lab = Lab::new();
    let (repo, _, _) = lab.synced();
    write(&repo, "f", "a corrupt object");
    lab.git(&repo, &["add", "f"]);
    lab.git(&repo, &["commit", "-qm", "f"]);
    let git = lab.cli(&repo);
    let files = git.outgoing().unwrap();
    let blob = files[0].blob.clone().unwrap();
    let object = repo.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    let mut perms = fs::metadata(&object).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&object, perms).unwrap();
    fs::write(&object, "garbage").unwrap();
    let e = git
        .read_committed(&files, 10, &mut |_, _| {})
        .unwrap_err()
        .to_string();
    // git's reason, not just its `<id> missing`: its words may change.
    assert!(e.contains(&format!("can't read the blob {blob}: ")), "{e}");
    assert!(!e.ends_with(&format!("{blob} missing")), "{e}");
}

/// Finding 6: a push URL of its own would keep pushes on the old remote.
#[test]
fn a_separate_push_url_is_refused_when_switching() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    lab.git(
        &repo,
        &["config", "remote.origin.pushurl", origin.to_str().unwrap()],
    );
    assert_eq!(
        s.set_remote(&url(&lab.bare("new.git"))),
        Err(SyncError::SeparatePushUrl)
    );
    assert_eq!(
        s.remote().unwrap().as_deref(),
        Some(origin.to_str().unwrap())
    );
}

/// Finding 7: whatever `clone.defaultRemoteName` says, the clone's remote
/// is origin.
#[test]
fn a_clone_s_remote_is_origin() {
    let lab = Lab::with_config("[clone]\n\tdefaultRemoteName = upstream\n");
    let (_, origin, _) = lab.synced();
    let copy = lab.path("copy");
    let s = lab.service(&copy);
    s.clone_remote(&url(&origin)).unwrap();
    assert_eq!(lab.git(&copy, &["remote"]).trim(), "origin");
    assert_eq!(s.pull(), Ok(Pulled::UpToDate));
}

/// Finding 8: a repository cloned inside isn't committed as an empty link.
#[test]
fn a_nested_repository_blocks_the_push() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    let plugin = repo.join("nvim/plugin");
    fs::create_dir_all(&plugin).unwrap();
    lab.git(&plugin, &["init", "-q"]);
    write(&plugin, "p.lua", "x");
    lab.git(&plugin, &["add", "."]);
    lab.git(&plugin, &["commit", "-qm", "p"]);
    assert_eq!(
        s.push(&PushRequest::default()),
        Err(SyncError::PushBlocked(PushBlocked::Nested {
            path: "nvim/plugin/".into()
        }))
    );
    assert_eq!(lab.files_in(&origin), ["a", "b"]);
}

/// Finding 9: a name that isn't UTF-8 in a commit not pushed yet. Made
/// through the index, so no file system holds it: this runs everywhere.
#[cfg(unix)]
#[test]
fn a_committed_name_that_isnt_utf8_must_be_renamed_in_its_commit() {
    use homr_sync::domain::BadName;
    use std::os::unix::ffi::OsStrExt;
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    write(&repo, "cafe", "x");
    let blob = lab.git(&repo, &["hash-object", "-w", "cafe"]);
    let mut entry = OsString::from(format!("100644,{},", blob.trim()));
    entry.push(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    let out = Command::new("git")
        .env_clear()
        .envs(lab.env.iter().cloned())
        .arg("-C")
        .arg(&repo)
        .args(["update-index", "--add", "--cacheinfo"])
        .arg(entry)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    lab.git(&repo, &["commit", "-qm", "bad name"]);

    // Renamed in a new commit: the first still holds the name.
    lab.git(&repo, &["rm", "-q", "--cached", "-r", "."]);
    lab.git(&repo, &["add", "."]);
    lab.git(&repo, &["commit", "-qm", "rename"]);
    assert!(lab.git(&repo, &["status", "--porcelain"]).is_empty());
    let e = s.push(&PushRequest::default()).unwrap_err();
    assert!(
        matches!(
            e,
            SyncError::NotUtf8 {
                name: BadName::Committed { .. },
                ..
            }
        ),
        "{e}"
    );
    assert!(e.to_string().contains("rename it in that commit"), "{e}");
    assert_eq!(lab.files_in(&origin), ["a", "b"], "nothing sent");

    // Both commits made one: the name is gone from what is pushed.
    lab.git(&repo, &["reset", "-q", "--soft", "origin/main"]);
    lab.git(&repo, &["commit", "-qm", "cafe"]);
    let report = s.push(&PushRequest::default()).unwrap();
    assert!(report.pushed, "{report:?}");
    assert_eq!(lab.files_in(&origin), ["a", "b", "cafe"]);
}

// --- Review of #21, round 2 -----------------------------------------------------

/// Finding 1: a submodule's own untracked files are nothing to commit.
#[test]
fn a_dirty_submodule_is_no_change() {
    let lab = Lab::new();
    let sub_remote = lab.bare("sub.git");
    let sub = lab.path("sub");
    fs::create_dir(&sub).unwrap();
    lab.git(&sub, &["init", "-q"]);
    write(&sub, "s", "s");
    lab.git(&sub, &["add", "s"]);
    lab.git(&sub, &["commit", "-qm", "s"]);
    lab.git(&sub, &["push", "-q", sub_remote.to_str().unwrap(), "main"]);
    let (repo, _, s) = lab.synced();
    lab.git(
        &repo,
        &[
            "submodule",
            "-q",
            "add",
            sub_remote.to_str().unwrap(),
            "plugin",
        ],
    );
    lab.git(&repo, &["commit", "-qm", "add plugin"]);
    s.push(&PushRequest::default()).unwrap();

    write(&repo.join("plugin"), "doc/tags", "generated");
    let before = lab.git(&repo, &["rev-parse", "HEAD"]);
    let report = s.push(&PushRequest::default()).unwrap();
    assert_eq!(report.committed, 0, "{report:?}");
    assert!(!report.pushed, "{report:?}");
    assert_eq!(lab.git(&repo, &["rev-parse", "HEAD"]), before);

    // Moved to another commit, it is a change.
    let inner = repo.join("plugin");
    lab.git(&inner, &["add", "doc/tags"]);
    lab.git(&inner, &["commit", "-qm", "tags"]);
    let report = s.push(&PushRequest::default()).unwrap();
    assert_eq!(report.committed, 1, "{report:?}");
}

/// Finding 2: a branch set to follow a URL, or a remote whose fetch
/// doesn't cover it, has no upstream git shows, and is still not origin's.
#[test]
fn a_branch_following_a_url_or_an_unfetched_remote_is_not_origin_s() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    let other = lab.bare("other.git");
    let other = other.to_str().unwrap();
    lab.git(&repo, &["config", "branch.main.remote", other]);
    lab.git(&repo, &["config", "branch.main.merge", "refs/heads/main"]);
    write(&repo, "c", "c");
    assert_eq!(
        s.push(&PushRequest::default()),
        Err(SyncError::PushBlocked(PushBlocked::NotOrigin {
            remote: other.into()
        }))
    );
    assert!(matches!(
        s.pull(),
        Err(SyncError::PullBlocked(PullBlocked::NotOrigin { .. }))
    ));

    lab.git(&repo, &["remote", "add", "fork", other]);
    lab.git(
        &repo,
        &[
            "config",
            "remote.fork.fetch",
            "+refs/heads/x:refs/remotes/fork/x",
        ],
    );
    lab.git(&repo, &["config", "branch.main.remote", "fork"]);
    assert_eq!(
        s.push(&PushRequest::default()),
        Err(SyncError::PushBlocked(PushBlocked::NotOrigin {
            remote: "fork".into()
        }))
    );
    assert_eq!(
        lab.git(&repo, &["config", "branch.main.remote"]).trim(),
        "fork"
    );
    assert_eq!(lab.files_in(&origin), ["a", "b"], "nothing sent");
}

/// Finding 3: a new, empty remote's upstream isn't "gone", it isn't made
/// yet: the message fits both.
#[test]
fn an_empty_remote_s_upstream_is_one_to_create() {
    let lab = Lab::new();
    let empty = lab.bare("empty.git");
    let copy = lab.path("copy");
    let s = lab.service(&copy);
    s.clone_remote(&url(&empty)).unwrap();
    let e = s.pull().unwrap_err().to_string();
    assert!(
        e.contains("\"origin/main\" isn't on the remote: push to create it"),
        "{e}"
    );
    write(&copy, "first", "x");
    let report = s.push(&PushRequest::default()).unwrap();
    assert!(report.pushed && report.committed == 1, "{report:?}");
    assert_eq!(lab.files_in(&empty), ["first"]);
}

// --- Review of #21, round 3 -----------------------------------------------------

/// Finding 1: a branch following origin's `main`, with origin's fetch
/// narrowed (a single-branch clone), pushes to `main`, not to a new branch
/// of its own name.
#[test]
fn a_branch_origin_s_fetch_doesnt_cover_pushes_to_what_it_follows() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    lab.git(&repo, &["push", "-q", "origin", "main:other"]);
    lab.git(
        &repo,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/other:refs/remotes/origin/other",
        ],
    );
    lab.git(&repo, &["checkout", "-q", "-b", "laptop"]);
    lab.git(&repo, &["config", "branch.laptop.remote", "origin"]);
    lab.git(&repo, &["config", "branch.laptop.merge", "refs/heads/main"]);
    assert_eq!(s.status().unwrap().upstream, None, "git shows none");
    write(&repo, "c", "c");
    let report = s.push(&PushRequest::default()).unwrap();
    assert!(report.pushed, "{report:?}");
    assert_eq!(
        lab.git(&origin, &["branch", "--format=%(refname:short)"])
            .trim(),
        "main\nother",
        "no laptop"
    );
    assert_eq!(lab.files_in(&origin), ["a", "b", "c"]);

    // A `merge` with no remote is what git ignores too: a first push, to a
    // branch of its own name.
    lab.git(&repo, &["checkout", "-q", "-b", "desk"]);
    lab.git(&repo, &["config", "branch.desk.merge", "refs/heads/main"]);
    write(&repo, "d", "d");
    s.push(&PushRequest::default()).unwrap();
    assert_eq!(
        lab.git(&origin, &["branch", "--format=%(refname:short)"])
            .trim(),
        "desk\nmain\nother"
    );
    assert_eq!(lab.files_in(&origin), ["a", "b", "c"], "main untouched");
    assert_eq!(
        lab.git(&repo, &["config", "branch.laptop.merge"]).trim(),
        "refs/heads/main",
        "still following main"
    );
}

/// Optional: an empty clone with nothing to commit has nothing to push,
/// rather than git's "src refspec HEAD does not match any".
#[test]
fn an_empty_clone_with_nothing_to_commit_pushes_nothing() {
    let lab = Lab::new();
    let empty = lab.bare("empty.git");
    let copy = lab.path("copy");
    let s = lab.service(&copy);
    s.clone_remote(&url(&empty)).unwrap();
    let report = s.push(&PushRequest::default()).unwrap();
    assert!(!report.pushed && report.committed == 0, "{report:?}");
}

// --- Review of #21, round 4 -----------------------------------------------------

/// A repository whose `main` holds an allowed token, pushed to `origin`.
fn with_allowed_token(lab: &Lab) -> (PathBuf, PathBuf, SyncService) {
    let (repo, origin, s) = lab.synced();
    write(&repo, "gh/config.yml", &format!("token: {}", token()));
    s.push(&PushRequest {
        message: None,
        allow_secrets: vec!["gh/config.yml".into()],
    })
    .unwrap();
    (repo, origin, s)
}

/// Finding 1: a push that would go anywhere but the one URL fetched from
/// stops before sending: what that fetch saw says nothing of what is there.
#[test]
fn a_push_elsewhere_than_the_fetch_is_refused() {
    let lab = Lab::new();
    let (repo, origin, s) = with_allowed_token(&lab);
    let other = lab.bare("other.git");
    let other_s = other.to_str().unwrap();
    let refused = |what: &str| {
        assert_eq!(
            s.push(&PushRequest::default()),
            Err(SyncError::SeparatePushUrl),
            "{what}"
        );
        assert!(
            lab.git(&other, &["for-each-ref"]).is_empty(),
            "{what}: nothing sent"
        );
    };

    lab.git(&repo, &["config", "remote.origin.pushurl", other_s]);
    refused("a push URL");
    lab.git(&repo, &["config", "--unset", "remote.origin.pushurl"]);

    lab.git(&repo, &["remote", "set-url", "--add", "origin", other_s]);
    refused("a second URL");
    lab.git(&repo, &["remote", "set-url", "--delete", "origin", other_s]);

    let rewrite = format!("url.{other_s}.pushInsteadOf");
    lab.git(&repo, &["config", &rewrite, origin.to_str().unwrap()]);
    refused("a push-only rewrite");
    lab.git(&repo, &["config", "--unset", &rewrite]);

    write(&repo, "c", "c");
    assert!(
        s.push(&PushRequest::default()).unwrap().pushed,
        "plain again"
    );
}

/// Finding 1: with origin's fetch narrowed, a branch the old remote had
/// isn't left behind to pass for the new one's after `homr remote`.
#[test]
fn a_narrowed_fetch_leaves_no_old_branch_to_hide_commits() {
    let lab = Lab::new();
    let (repo, _, s) = with_allowed_token(&lab);
    lab.git(&repo, &["push", "-q", "origin", "main:laptop"]);
    lab.git(&repo, &["fetch", "-q", "origin"]);
    lab.git(&repo, &["remote", "set-branches", "origin", "main"]);
    // The new remote has main from before the token.
    let new = lab.bare("new.git");
    lab.git(
        &repo,
        &[
            "push",
            "-q",
            new.to_str().unwrap(),
            "HEAD~1:refs/heads/main",
        ],
    );
    s.set_remote(&url(&new)).unwrap();
    assert!(
        matches!(
            s.push(&PushRequest::default()),
            Err(SyncError::SecretsFound(_))
        ),
        "the token's commit is scanned again"
    );
    assert_eq!(lab.files_in(&new), ["a", "b"], "nothing sent");
}

/// Finding 2: git failing on the `HEAD` check isn't "no commit yet".
#[cfg(unix)]
#[test]
fn a_failing_head_check_fails_the_scan() {
    let lab = Lab::new();
    let (repo, _, _) = lab.synced();
    let git = GitCli::new(repo, lab.fake_git("--verify", "echo broken >&2; exit 128"));
    let e = git.outgoing().unwrap_err().to_string();
    assert!(e.contains("rev-parse failed: broken"), "{e}");
}

/// Finding 3: git writing a lot on stderr while it answers doesn't leave
/// it and homr waiting on each other.
#[cfg(unix)]
#[test]
fn a_chatty_cat_file_doesnt_hang() {
    let lab = Lab::new();
    let (repo, _, _) = lab.synced();
    write(&repo, "f", "content");
    lab.git(&repo, &["add", "f"]);
    lab.git(&repo, &["commit", "-qm", "f"]);
    let env = lab.fake_git("--batch", "head -c 1048576 /dev/zero | tr '\\0' e >&2");
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let git = GitCli::new(repo, env);
        let files = git.outgoing().unwrap();
        let mut read = Vec::new();
        let result = git.read_committed(&files, 100, &mut |_, start| read.push(start.to_vec()));
        let _ = done.send((result, read));
    });
    let (result, read) = finished
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("reading blobs hung");
    result.unwrap();
    assert_eq!(read, [b"content".to_vec()]);
}

/// Finding 4: a rename only in the working tree (`git add -N` the new
/// name) commits the old file's deletion too.
#[test]
fn a_working_tree_rename_drops_the_old_file() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    fs::rename(repo.join("a"), repo.join("renamed")).unwrap();
    lab.git(&repo, &["add", "-N", "renamed"]);
    let report = s.push(&PushRequest::default()).unwrap();
    assert!(report.pushed, "{report:?}");
    assert_eq!(lab.files_in(&origin), ["b", "renamed"]);
}

// --- Review of #21, round 5 -----------------------------------------------------

/// Finding 1: with a `pushInsteadOf` rewrite (an HTTPS origin pushed over
/// SSH), pointing origin at the address it pushes to is the way out the
/// error gives.
#[test]
fn origin_at_its_push_address_is_the_way_out_of_a_rewrite() {
    let lab = Lab::new();
    let (repo, origin, s) = lab.synced();
    let ssh = lab.bare("ssh.git");
    let rewrite = format!("url.{}.pushInsteadOf", ssh.to_str().unwrap());
    lab.git(&repo, &["config", &rewrite, origin.to_str().unwrap()]);
    let e = s.push(&PushRequest::default()).unwrap_err();
    assert_eq!(e, SyncError::SeparatePushUrl);
    assert!(
        e.to_string()
            .contains("point origin at the address it pushes to instead (homr remote <url>)"),
        "{e}"
    );
    s.set_remote(&url(&ssh)).unwrap();
    assert!(s.push(&PushRequest::default()).unwrap().pushed);
    assert_eq!(lab.files_in(&ssh), ["a", "b"]);
}

/// Optional: `push.followTags` doesn't send annotated tags, whose messages
/// nobody scanned.
#[test]
fn a_push_sends_no_tags() {
    let lab = Lab::with_config("[push]\n\tfollowTags = true\n");
    let (repo, origin, s) = lab.synced();
    write(&repo, "c", "c");
    lab.git(&repo, &["add", "c"]);
    lab.git(&repo, &["commit", "-qm", "c"]);
    lab.git(&repo, &["tag", "-a", "v1", "-m", "a tag message"]);
    assert!(s.push(&PushRequest::default()).unwrap().pushed);
    assert_eq!(lab.files_in(&origin), ["a", "b", "c"]);
    assert!(lab.git(&origin, &["tag"]).is_empty(), "no tag sent");
}
