//! Every git command homr runs is built here (`docs/ARCHITECTURE.md` §6):
//! each starts `git -c protocol.ext.allow=never --no-replace-objects` (so
//! the history scanned is the history pushed), works on the repository
//! by `-C <repository>` (`init` and `clone`, which make it, by its path),
//! puts URLs, paths and revisions after `--end-of-options`, and runs with
//! git's redirecting variables taken out of the environment.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::domain::{CommitMessage, ORIGIN, RemoteUrl, SyncError};

/// The `GIT_*` variables git keeps: who you are, how you sign in, which
/// configuration files are yours. Every other one is dropped: `GIT_DIR`,
/// `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_CONFIG_PARAMETERS`,
/// `GIT_CONFIG_COUNT` and the rest could point git at another repository
/// or give it settings homr didn't choose.
const KEPT: &[&str] = &[
    "GIT_ASKPASS",
    "GIT_AUTHOR_DATE",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_NAME",
    "GIT_COMMITTER_DATE",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_SSH_VARIANT",
    "GIT_TERMINAL_PROMPT",
];

/// `env` without the `GIT_*` variables git doesn't keep ([`KEPT`]).
pub(super) fn scrub(
    env: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    env.into_iter()
        .filter(|(name, _)| {
            !name.as_encoded_bytes().starts_with(b"GIT_")
                || name.to_str().is_some_and(|n| KEPT.contains(&n))
        })
        .collect()
}

fn args<const N: usize>(list: [&str; N]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

// --- The commands --------------------------------------------------------

/// Empty if the repository is its top, `../` and so on below it.
pub(super) fn show_cdup() -> Vec<OsString> {
    args(["rev-parse", "--show-cdup"])
}

pub(super) fn init(repo: &Path) -> Vec<OsString> {
    let mut a = args(["init", "--initial-branch=main", "--end-of-options"]);
    a.push(repo.into());
    a
}

pub(super) fn clone(url: &RemoteUrl, repo: &Path) -> Vec<OsString> {
    // `--origin`: whatever `clone.defaultRemoteName` says, homr's is origin.
    let mut a = args([
        "clone",
        "--no-recurse-submodules",
        "--origin",
        ORIGIN,
        "--end-of-options",
    ]);
    a.push(url.as_str().into());
    a.push(repo.into());
    a
}

/// Exits 1, with nothing, if there is no `origin`.
pub(super) fn remote_url() -> Vec<OsString> {
    args(["config", "--get", "remote.origin.url"])
}

/// Exits 1, with nothing, if `origin` has no push URL of its own.
pub(super) fn push_urls() -> Vec<OsString> {
    args(["config", "--get-all", "remote.origin.pushurl"])
}

pub(super) fn set_remote(url: &RemoteUrl, add: bool) -> Vec<OsString> {
    let verb = if add { "add" } else { "set-url" };
    let mut a = args(["remote", verb, "--end-of-options", ORIGIN]);
    a.push(url.as_str().into());
    a
}

/// A submodule counts as changed only when it points at another commit:
/// its own untracked or uncommitted files are nothing `git add` could stage
/// here (`--ignore-submodules=dirty`).
pub(super) fn status() -> Vec<OsString> {
    args([
        "--no-optional-locks",
        "status",
        "--porcelain=v2",
        "--branch",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=dirty",
    ])
}

/// The branch's `key` setting (`remote`, `merge`): what it follows, read
/// from its settings, which hold it even before its first commit, and even
/// where git shows no upstream (a URL, a remote whose fetch doesn't cover
/// it). Exits 1, with nothing, if it isn't set.
pub(super) fn branch_setting(branch: &str, key: &str) -> Vec<OsString> {
    let mut a = args(["config", "--get"]);
    a.push(format!("branch.{branch}.{key}").into());
    a
}

/// The current branch as a full ref; exits 1 when `HEAD` is detached.
pub(super) fn current_branch() -> Vec<OsString> {
    args(["symbolic-ref", "--quiet", "HEAD"])
}

/// Every branch, whatever `remote.origin.fetch` covers, so the prune
/// leaves no reference to a branch `origin` no longer has (a narrowed
/// fetch prunes only what it covers).
pub(super) fn fetch() -> Vec<OsString> {
    args([
        "fetch",
        "--prune",
        "--no-recurse-submodules",
        "--end-of-options",
        ORIGIN,
        "+refs/heads/*:refs/remotes/origin/*",
    ])
}

/// Where a fetch from `origin` reads (the first) and a push goes (all of
/// them), each line a URL as git will use it, rewrites applied.
pub(super) fn origin_urls(push: bool) -> Vec<OsString> {
    let mut a = args(["remote", "get-url", "--all"]);
    if push {
        a.push("--push".into());
    }
    a.extend(args(["--end-of-options", ORIGIN]));
    a
}

pub(super) fn fast_forward() -> Vec<OsString> {
    args(["merge", "--ff-only", "--end-of-options", "@{upstream}"])
}

/// Exits 1, with nothing, before the first commit. No `--end-of-options`:
/// `HEAD` is a fixed word, and `rev-parse` only takes that option from git
/// 2.30, where an older one might exit 1 on it, passing for "no commit".
pub(super) fn has_head() -> Vec<OsString> {
    args(["rev-parse", "--verify", "--quiet", "HEAD"])
}

/// The commits on no `origin` branch: what a push would send (a branch's
/// upstream, on `origin`, is one of them).
pub(super) fn outgoing_commits() -> Vec<OsString> {
    args(["rev-list", "HEAD", "--not", "--remotes=origin"])
}

/// For each commit given on stdin: its id, then each file it adds or
/// changes, against each parent (`-m`: what a merge's resolution added
/// too), renames as additions, deletions left out.
pub(super) fn files_of_commits() -> Vec<OsString> {
    args([
        "diff-tree",
        "--stdin",
        "-r",
        "-z",
        "--no-renames",
        "--diff-filter=d",
        "-m",
        "--root",
        "--always",
    ])
}

/// Blobs by id on stdin, one a line; each comes back as
/// `<id> blob <size>\n<content>\n`.
pub(super) fn read_blobs() -> Vec<OsString> {
    args(["cat-file", "--batch"])
}

/// Paths on stdin, `\0` after each, taken literally.
pub(super) fn stage() -> Vec<OsString> {
    args([
        "--literal-pathspecs",
        "add",
        "--all",
        "--pathspec-from-file=-",
        "--pathspec-file-nul",
    ])
}

/// The message on stdin, kept as written (a line starting `#` too).
pub(super) fn commit() -> Vec<OsString> {
    args(["commit", "--file=-", "--cleanup=whitespace"])
}

/// To `origin` always: `HEAD` to `branch` there (the one the branch
/// follows), or, with none, to a branch of its name. With `set_upstream`,
/// that becomes what it follows. Never the submodules
/// (`submodule.recurse` would push theirs, unscanned), nor tags.
pub(super) fn push(branch: Option<&str>, set_upstream: bool) -> Vec<OsString> {
    // Nor tags: `push.followTags` would send annotated ones, unscanned.
    let mut a = args(["push", "--no-recurse-submodules", "--no-follow-tags"]);
    if set_upstream {
        a.push("--set-upstream".into());
    }
    a.extend(args(["--end-of-options", ORIGIN]));
    a.push(match branch {
        Some(branch) => format!("HEAD:{branch}").into(),
        None => "HEAD".into(),
    });
    a
}

// --- Running them --------------------------------------------------------

/// git, for one repository, with a scrubbed environment.
pub(super) struct Git {
    repo: PathBuf,
    env: Vec<(OsString, OsString)>,
}

impl Git {
    pub(super) fn new(repo: PathBuf, env: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            repo,
            env: scrub(env),
        }
    }

    pub(super) fn repo(&self) -> &Path {
        &self.repo
    }

    /// `git -c protocol.ext.allow=never --no-replace-objects [-C
    /// <repository>] <args>`, nothing on
    /// stdin unless given, its output captured.
    pub(super) fn command(&self, in_repo: bool, args: &[OsString]) -> Command {
        let mut c = Command::new("git");
        c.env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .args(["-c", "protocol.ext.allow=never", "--no-replace-objects"]);
        if in_repo {
            c.arg("-C").arg(&self.repo);
        }
        c.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    /// Run it to the end, `input` on stdin (written while the output is
    /// read, so neither side waits on the other).
    pub(super) fn output(
        &self,
        action: &'static str,
        mut command: Command,
        input: Option<Vec<u8>>,
    ) -> Result<Output, SyncError> {
        if input.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command
            .spawn()
            .map_err(|e| SyncError::git(action, &format!("couldn't run git: {e}")))?;
        let writer = match (input, child.stdin.take()) {
            (Some(bytes), Some(mut stdin)) => {
                Some(std::thread::spawn(move || stdin.write_all(&bytes)))
            }
            _ => None,
        };
        let output = child
            .wait_with_output()
            .map_err(|e| SyncError::git(action, &format!("couldn't run git: {e}")))?;
        // A write that failed because git stopped reading shows in its
        // exit status and message, which say more.
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        Ok(output)
    }

    /// Run it; its stdout if it succeeded, else what it said, as an error.
    pub(super) fn run(
        &self,
        action: &'static str,
        in_repo: bool,
        args: &[OsString],
        input: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, SyncError> {
        let output = self.output(action, self.command(in_repo, args), input)?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(failed(action, &output))
        }
    }
}

/// What git said when `action` failed: its stderr, else its stdout.
pub(super) fn failed(action: &'static str, output: &Output) -> SyncError {
    let said = if output.stderr.iter().all(u8::is_ascii_whitespace) {
        &output.stdout
    } else {
        &output.stderr
    };
    SyncError::git(action, &String::from_utf8_lossy(said))
}

/// A commit message for git's stdin.
pub(super) fn message_bytes(message: &CommitMessage) -> Vec<u8> {
    message.as_str().as_bytes().to_vec()
}

/// Paths for git's stdin, `\0` after each.
pub(super) fn nul_list(paths: &[String]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for path in paths {
        bytes.extend_from_slice(path.as_bytes());
        bytes.push(0);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[OsString]) -> Vec<&str> {
        args.iter().map(|a| a.to_str().unwrap()).collect()
    }

    fn full(git: &Git, in_repo: bool, args: &[OsString]) -> Vec<String> {
        git.command(in_repo, args)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn every_command_refuses_ext_and_works_on_the_repository() {
        let git = Git::new("/home/u/dotfiles".into(), []);
        assert_eq!(
            full(&git, true, &status())[..5],
            [
                "-c",
                "protocol.ext.allow=never",
                "--no-replace-objects",
                "-C",
                "/home/u/dotfiles"
            ]
        );
        assert_eq!(
            full(&git, false, &init(Path::new("/home/u/dotfiles")))[..3],
            ["-c", "protocol.ext.allow=never", "--no-replace-objects"]
        );
    }

    /// One fetch, for refresh and push alike (issue #20).
    #[test]
    fn the_fetch_prunes_every_branch_and_skips_submodules_from_origin_only() {
        assert_eq!(
            strings(&fetch()),
            [
                "fetch",
                "--prune",
                "--no-recurse-submodules",
                "--end-of-options",
                "origin",
                "+refs/heads/*:refs/remotes/origin/*"
            ]
        );
    }

    /// Issue #22: no `--end-of-options` for `rev-parse`, which git 2.28
    /// may not know there.
    #[test]
    fn the_head_check_takes_no_end_of_options() {
        assert_eq!(
            strings(&has_head()),
            ["rev-parse", "--verify", "--quiet", "HEAD"]
        );
    }

    #[test]
    fn a_submodule_s_own_changes_aren_t_listed() {
        assert!(strings(&status()).contains(&"--ignore-submodules=dirty"));
        assert_eq!(
            strings(&branch_setting("laptop", "remote")),
            ["config", "--get", "branch.laptop.remote"]
        );
    }

    #[test]
    fn urls_paths_and_revisions_come_after_end_of_options() {
        let url = RemoteUrl::new("ssh://git@host/dots").unwrap();
        let repo = Path::new("/home/u/dotfiles");
        for (a, after) in [
            (
                clone(&url, repo),
                vec!["ssh://git@host/dots", "/home/u/dotfiles"],
            ),
            (init(repo), vec!["/home/u/dotfiles"]),
            (
                set_remote(&url, true),
                vec!["origin", "ssh://git@host/dots"],
            ),
            (
                set_remote(&url, false),
                vec!["origin", "ssh://git@host/dots"],
            ),
            (
                fetch(),
                vec!["origin", "+refs/heads/*:refs/remotes/origin/*"],
            ),
            (origin_urls(true), vec!["origin"]),
            (fast_forward(), vec!["@{upstream}"]),
            (push(None, true), vec!["origin", "HEAD"]),
            (
                push(Some("refs/heads/main"), false),
                vec!["origin", "HEAD:refs/heads/main"],
            ),
        ] {
            let a = strings(&a);
            let at = a.iter().position(|x| *x == "--end-of-options").unwrap();
            assert_eq!(a[at + 1..], after, "{a:?}");
        }
        assert_eq!(
            strings(&clone(&url, repo))[1..4],
            ["--no-recurse-submodules", "--origin", "origin"]
        );
        assert_eq!(
            strings(&push(None, true))[1..4],
            [
                "--no-recurse-submodules",
                "--no-follow-tags",
                "--set-upstream"
            ]
        );
        assert_eq!(
            strings(&push(Some("refs/heads/main"), false))[1..3],
            ["--no-recurse-submodules", "--no-follow-tags"]
        );
    }

    #[test]
    fn staging_takes_paths_literally_from_stdin() {
        assert_eq!(
            strings(&stage()),
            [
                "--literal-pathspecs",
                "add",
                "--all",
                "--pathspec-from-file=-",
                "--pathspec-file-nul"
            ]
        );
        assert_eq!(nul_list(&["a b".into(), "*".into()]), b"a b\0*\0");
    }

    #[test]
    fn git_s_redirecting_variables_are_dropped() {
        let env = [
            ("PATH", "/bin"),
            ("HOME", "/home/u"),
            ("SSH_AUTH_SOCK", "/tmp/agent"),
            ("GIT_DIR", "/elsewhere/.git"),
            ("GIT_WORK_TREE", "/elsewhere"),
            ("GIT_INDEX_FILE", "/elsewhere/index"),
            ("GIT_CONFIG_PARAMETERS", "'core.hooksPath'='/x'"),
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_EXEC_PATH", "/x"),
            ("GIT_SSH_COMMAND", "ssh -i key"),
            ("GIT_AUTHOR_NAME", "Me"),
            ("GIT_CONFIG_GLOBAL", "/home/u/.gitconfig"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let kept: Vec<String> = scrub(env)
            .into_iter()
            .map(|(k, _)| k.into_string().unwrap())
            .collect();
        assert_eq!(
            kept,
            [
                "PATH",
                "HOME",
                "SSH_AUTH_SOCK",
                "GIT_SSH_COMMAND",
                "GIT_AUTHOR_NAME",
                "GIT_CONFIG_GLOBAL"
            ]
        );
    }

    #[test]
    fn a_failure_says_what_git_said() {
        let git = Git::new(".".into(), std::env::vars_os());
        let e = git
            .run("status", false, &args(["no-such-command-homr"]), None)
            .unwrap_err()
            .to_string();
        assert!(
            e.starts_with("git status failed: git: 'no-such-command-homr'"),
            "{e}"
        );
    }
}
