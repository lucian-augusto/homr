//! `init`, `clone`, `remote`, `push` and the repository's part of
//! `status`, through `homr::run`: a temporary `$HOME`, real git with a
//! configuration of the test's own, and local bare repositories as remotes.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use homr::{EXIT_FAILED, EXIT_OK, EXIT_USAGE, Env};

struct Home {
    _tmp: tempfile::TempDir,
    base: PathBuf,
}

#[derive(Debug)]
struct Ran {
    code: u8,
    out: String,
    err: String,
}

impl Home {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        fs::create_dir(base.join("home")).unwrap();
        fs::write(
            base.join("gitconfig"),
            "[user]\n\tname = Tester\n\temail = t@example.com\n\
             [init]\n\tdefaultBranch = main\n[advice]\n\tdetachedHead = false\n",
        )
        .unwrap();
        Self { _tmp: tmp, base }
    }

    fn home(&self) -> PathBuf {
        self.base.join("home")
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.home().join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.at(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn vars(&self) -> Vec<(OsString, OsString)> {
        let mut vars: Vec<(OsString, OsString)> = vec![
            ("HOME".into(), self.home().into_os_string()),
            (
                "GIT_CONFIG_GLOBAL".into(),
                self.base.join("gitconfig").into_os_string(),
            ),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ];
        if let Some(path) = std::env::var_os("PATH") {
            vars.push(("PATH".into(), path));
        }
        vars
    }

    fn env(&self) -> Env {
        Env {
            home: Some(self.home()),
            config_home: None,
            state_home: None,
            cwd: Some(self.home()),
            vars: self.vars(),
        }
    }

    fn run(&self, args: &[&str]) -> Ran {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = homr::run(
            std::iter::once("homr").chain(args.iter().copied()),
            &self.env(),
            &mut out,
            &mut err,
        );
        Ran {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .env_clear()
            .envs(self.vars())
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// An empty bare repository, outside `$HOME`.
    fn bare(&self, name: &str) -> String {
        let path = self.base.join(name);
        self.git(
            &self.base,
            &["init", "-q", "--bare", path.to_str().unwrap()],
        );
        path.to_str().unwrap().to_owned()
    }

    fn files_in(&self, bare: &str) -> Vec<String> {
        self.git(Path::new(bare), &["ls-tree", "-r", "--name-only", "main"])
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn token() -> String {
    ["gh", "p_", &"a".repeat(36)].concat()
}

#[test]
fn init_remote_push_and_status() {
    let h = Home::new();
    let ran = h.run(&["init"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(
        ran.out.starts_with(
            "Created a git repository in ~/dotfiles.\nWrote a starter homr.toml.\n\nNext:"
        ),
        "{}",
        ran.out
    );
    assert_eq!(
        fs::read_to_string(h.at("dotfiles/homr.toml")).unwrap(),
        homr::commands::STARTER_MANIFEST
    );
    // The starter manifest reads as one: all comments.
    let ran = h.run(&["list"]);
    assert_eq!((ran.code, ran.err.as_str()), (EXIT_OK, ""), "{ran:?}");

    h.write("dotfiles/kitty/kitty.conf", "font_size 12");
    let ran = h.run(&["status"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(
        ran.out.ends_with(
            "\nRepository ~/dotfiles, on main\n  no remote yet (homr remote <url>)\n  \
             no commit yet\n  2 changes to commit:\n    new       homr.toml\n    \
             new       kitty/kitty.conf\n"
        ),
        "{}",
        ran.out
    );

    let ran = h.run(&["remote"]);
    assert_eq!(ran.out, "No remote yet: set one with homr remote <url>.\n");
    let ran = h.run(&["push"]);
    assert_eq!(ran.code, EXIT_FAILED);
    assert!(
        ran.err.contains("set one with `homr remote <url>`"),
        "{ran:?}"
    );

    let origin = h.bare("origin.git");
    let ran = h.run(&["remote", &origin]);
    assert_eq!(ran.out, format!("origin is now {origin}.\n"));
    assert_eq!(h.run(&["remote"]).out, format!("origin: {origin}\n"));

    let ran = h.run(&["push", "-m", "First"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert_eq!(
        ran.out,
        "Committed 2 changes.\nPushed to origin, and the branch follows it from now on.\n"
    );
    assert_eq!(h.files_in(&origin), ["homr.toml", "kitty/kitty.conf"]);
    assert_eq!(
        h.git(Path::new(&origin), &["log", "-1", "--format=%s", "main"]),
        "First\n"
    );

    let ran = h.run(&["status"]);
    assert!(
        ran.out.ends_with(
            "  up to date with origin/main, as of the last fetch\n  nothing to commit\n"
        ),
        "{}",
        ran.out
    );
    assert_eq!(h.run(&["update"]).out, "Nothing to push.\n", "the alias");
}

#[test]
fn a_secret_stops_the_push_and_is_named() {
    let h = Home::new();
    let origin = h.bare("origin.git");
    h.run(&["init"]);
    h.run(&["remote", &origin]);
    h.run(&["push"]);
    h.write("dotfiles/gh/hosts.yml", &format!("token: {}", token()));
    h.write("dotfiles/env/.env", "A=1");

    let ran = h.run(&["push"]);
    assert_eq!(ran.code, EXIT_FAILED, "{ran:?}");
    assert_eq!(ran.out, "");
    let lines: Vec<&str> = ran.err.lines().collect();
    assert_eq!(
        lines[0],
        "homr: error: nothing was committed or pushed: 2 files look like secrets:"
    );
    assert!(lines[1].starts_with("  env/.env: "), "{}", ran.err);
    assert!(
        lines[2].starts_with("  gh/hosts.yml: it is gh's"),
        "{}",
        ran.err
    );
    assert!(
        lines[3].contains("homr push --allow-secret <path>"),
        "{}",
        ran.err
    );
    assert!(!ran.err.contains(&token()), "the secret itself isn't shown");
    assert_eq!(h.files_in(&origin), ["homr.toml"], "nothing sent");

    let ran = h.run(&[
        "push",
        "--allow-secret",
        "gh/hosts.yml",
        "--allow-secret",
        "env/.env",
        "--allow-secret",
        "nope",
    ]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert_eq!(ran.out, "Committed 2 changes.\nPushed to origin.\n");
    assert!(
        ran.err
            .contains("homr: warning: pushed gh/hosts.yml although it is gh's"),
        "{}",
        ran.err
    );
    assert!(
        ran.err.contains(
            "homr: warning: --allow-secret nope: nothing by that name looked like a secret"
        ),
        "{}",
        ran.err
    );
}

/// A secret committed by hand, not pushed yet: every commit that holds it
/// is named, shortened, since each has to be fixed.
#[test]
fn a_committed_secret_names_its_commits() {
    let h = Home::new();
    let origin = h.bare("origin.git");
    h.run(&["init"]);
    h.run(&["remote", &origin]);
    h.run(&["push"]);
    let repo = h.at("dotfiles");
    for (i, text) in ["one", "two"].iter().enumerate() {
        h.write("dotfiles/id_ed25519", text);
        h.git(&repo, &["add", "."]);
        h.git(&repo, &["commit", "-qm", &format!("c{i}")]);
    }
    let ids: Vec<String> = h
        .git(&repo, &["log", "--format=%H", "-2"])
        .lines()
        .map(|id| id[..12].to_owned())
        .collect();
    h.write("dotfiles/id_ed25519", "three");
    let ran = h.run(&["push"]);
    assert_eq!(ran.code, EXIT_FAILED, "{ran:?}");
    let line = ran.err.lines().nth(1).unwrap();
    assert!(line.starts_with("  id_ed25519: "), "{line}");
    // Newest first, as git lists them.
    assert!(
        line.ends_with(&format!(
            " (in commits {}, {}, and not yet committed)",
            ids[0], ids[1]
        )),
        "{line}"
    );
}

#[test]
fn clone_then_point_homr_at_it() {
    let h = Home::new();
    let origin = h.bare("origin.git");
    h.run(&["init"]);
    h.write("dotfiles/kitty/kitty.conf", "x");
    h.run(&["remote", &origin]);
    h.run(&["push"]);

    // The default place: nothing to write in config.toml.
    let other = Home::new();
    let ran = other.run(&["clone", &origin]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(
        ran.out.starts_with(&format!(
            "Cloned {origin} into ~/dotfiles.\n\nNext: homr list"
        )),
        "{}",
        ran.out
    );
    assert!(!other.at(".config/homr/config.toml").exists());
    assert!(other.run(&["list"]).out.contains("kitty"));
    let ran = other.run(&["clone", &origin]);
    assert_eq!(ran.code, EXIT_FAILED);
    assert!(ran.err.contains("already a git repository"), "{ran:?}");

    // Somewhere else: config.toml is written, naming it.
    let third = Home::new();
    let ran = third.run(&["--repo", "work/dots", "clone", &origin]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(
        ran.out
            .contains("homr uses it from now on (~/.config/homr/config.toml).\n"),
        "{}",
        ran.out
    );
    assert_eq!(
        fs::read_to_string(third.at(".config/homr/config.toml")).unwrap(),
        "# homr's settings\nrepo = \"~/work/dots\"\n"
    );
    assert!(
        third.run(&["list"]).out.contains("kitty"),
        "used from now on"
    );

    // And again elsewhere: the file isn't rewritten, the line is given.
    let ran = third.run(&["--repo", "elsewhere", "init"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(
        ran.out.contains(
            "~/.config/homr/config.toml names another repository: to use this one without \
             --repo, put repo = \"~/elsewhere\" there.\n"
        ),
        "{}",
        ran.out
    );
    assert_eq!(
        fs::read_to_string(third.at(".config/homr/config.toml")).unwrap(),
        "# homr's settings\nrepo = \"~/work/dots\"\n"
    );
}

#[test]
fn init_keeps_a_manifest_that_is_there() {
    let h = Home::new();
    h.write("dotfiles/homr.toml", "ignore = [\"scripts\"]\n");
    let ran = h.run(&["init"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(!ran.out.contains("starter"), "{}", ran.out);
    assert_eq!(
        fs::read_to_string(h.at("dotfiles/homr.toml")).unwrap(),
        "ignore = [\"scripts\"]\n"
    );
    let ran = h.run(&["init"]);
    assert!(
        ran.out
            .starts_with("~/dotfiles is a git repository already.\n"),
        "{}",
        ran.out
    );
}

/// A URL with credentials is refused, and never printed whole: not by
/// homr, not by clap.
#[test]
fn credentials_in_a_url_are_never_shown() {
    let h = Home::new();
    h.run(&["init"]);
    let url = format!("https://me:{}@github.com/me/dots.git", token());
    for args in [&["remote", &url][..], &["clone", &url]] {
        let ran = h.run(args);
        assert_eq!(ran.code, EXIT_FAILED, "{args:?}: {ran:?}");
        assert!(
            ran.err
                .contains("https://***@github.com/me/dots.git is refused"),
            "{}",
            ran.err
        );
        assert!(!ran.err.contains(&token()) && !ran.out.contains(&token()));
    }

    // A branch set by hand to follow such a URL: its status says so,
    // redacted, with no counts that would look up to date.
    let repo = h.at("dotfiles");
    h.git(&repo, &["config", "branch.main.remote", &url]);
    h.git(&repo, &["config", "branch.main.merge", "refs/heads/main"]);
    h.git(&repo, &["commit", "-qm", "first", "--allow-empty"]);
    let ran = h.run(&["status"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(
        ran.out.contains(
            "  follows https://***@github.com/me/dots.git, not origin: homr won't push or \
             refresh it\n"
        ),
        "{}",
        ran.out
    );
    assert!(!ran.out.contains("up to date") && !ran.out.contains(&token()));
}

#[test]
fn status_of_a_folder_that_isnt_a_repository_yet() {
    let h = Home::new();
    h.write("dotfiles/kitty/kitty.conf", "x");
    let ran = h.run(&["status"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(
        ran.out.ends_with(
            "\nRepository ~/dotfiles: not a git repository yet (homr init, or homr clone <url>)\n"
        ),
        "{}",
        ran.out
    );
    // Named packages: only theirs.
    let ran = h.run(&["status", "kitty"]);
    assert!(!ran.out.contains("Repository"), "{}", ran.out);
}

/// git missing (or failing) leaves the packages' status whole, with a
/// warning.
#[test]
fn status_without_git_warns_and_goes_on() {
    let h = Home::new();
    h.write("dotfiles/kitty/kitty.conf", "x");
    let mut env = h.env();
    env.vars.retain(|(k, _)| k != "PATH");
    env.vars.push(("PATH".into(), "/nonexistent".into()));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = homr::run(["homr", "status"], &env, &mut out, &mut err);
    let (out, err) = (
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    );
    assert_eq!(code, EXIT_OK, "{out}{err}");
    assert!(out.starts_with("kitty → ~/.config/kitty\n"), "{out}");
    assert!(
        err.starts_with("homr: warning: the repository's state is unknown: "),
        "{err}"
    );
}

#[test]
fn an_empty_remote_has_nothing_to_push_yet() {
    let h = Home::new();
    let empty = h.bare("empty.git");
    let ran = h.run(&["clone", &empty]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    let ran = h.run(&["status"]);
    assert!(
        ran.out.ends_with("  no commit yet\n  nothing to commit\n"),
        "{}",
        ran.out
    );
    let ran = h.run(&["push"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert_eq!(
        ran.out,
        "Nothing to push yet: the repository has no commit. Add files, then homr push.\n"
    );
}

#[test]
fn a_message_is_checked_and_the_alias_takes_flags() {
    let h = Home::new();
    let ran = h.run(&["push", "-m", "   "]);
    assert_eq!(ran.code, EXIT_USAGE, "{ran:?}");
    assert!(ran.err.contains("commit message refused"), "{}", ran.err);
    let ran = h.run(&["update", "--allow-secret"]);
    assert_eq!(ran.code, EXIT_USAGE, "{ran:?}");
    assert_eq!(h.run(&["clone"]).code, EXIT_USAGE);
}

/// Writes that always fail, as a full disk or a closed pipe does.
struct Failing;

impl std::io::Write for Failing {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::StorageFull.into())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Showing the remote is a report and nothing else: lost, it fails. Setting
/// it changed the repository: that keeps its code.
#[test]
fn a_lost_remote_report_fails_only_when_it_was_the_result() {
    let h = Home::new();
    h.run(&["init"]);
    let origin = h.bare("origin.git");
    let run = |args: &[&str]| {
        let mut err = Vec::new();
        let code = homr::run(
            std::iter::once("homr").chain(args.iter().copied()),
            &h.env(),
            &mut Failing,
            &mut err,
        );
        (code, String::from_utf8(err).unwrap())
    };
    let (code, err) = run(&["remote", &origin]);
    assert_eq!(code, EXIT_OK, "{err}");
    assert!(
        err.contains("the command finished, but its report"),
        "{err}"
    );
    let (code, err) = run(&["remote"]);
    assert_eq!(code, EXIT_FAILED, "{err}");
    assert!(err.contains("the report couldn't be printed"), "{err}");
}

// --- Review of #23 --------------------------------------------------------------

/// A repository in `~/dotfiles` pushed to a new bare `origin.git`.
fn pushed(h: &Home) -> String {
    let origin = h.bare("origin.git");
    h.run(&["init"]);
    h.run(&["remote", &origin]);
    assert_eq!(h.run(&["push"]).code, EXIT_OK);
    origin
}

/// Finding 1: one path holding two kinds of secret in two commits names
/// both, each with its commit, before and after it is let through.
#[test]
fn every_kind_of_secret_in_a_file_is_named() {
    let h = Home::new();
    pushed(&h);
    let repo = h.at("dotfiles");
    let mut ids = Vec::new();
    for text in [
        format!("token: {}", token()),
        "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk=\n".to_owned(),
    ] {
        h.write("dotfiles/notes.txt", &text);
        h.git(&repo, &["add", "."]);
        h.git(&repo, &["commit", "-qm", "notes"]);
        ids.push(h.git(&repo, &["rev-parse", "HEAD"])[..12].to_owned());
    }
    let ran = h.run(&["push"]);
    assert_eq!(ran.code, EXIT_FAILED, "{ran:?}");
    let lines: Vec<&str> = ran.err.lines().collect();
    assert_eq!(
        lines[..3],
        [
            "homr: error: nothing was committed or pushed: 1 file looks like a secret:",
            &format!("  notes.txt: it holds a private key (in commit {})", ids[1]),
            &format!(
                "  notes.txt: it holds what looks like a GitHub token (in commit {})",
                ids[0]
            ),
        ]
    );

    let ran = h.run(&["push", "--allow-secret", "notes.txt"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(
        ran.err.contains("although it holds a private key"),
        "{}",
        ran.err
    );
    assert!(
        ran.err
            .contains("although it holds what looks like a GitHub token")
    );
}

/// Finding 2: `$HOME` itself, and a path through `..`, are saved so
/// that homr reads them back, and the `..` one survives its folder going.
#[test]
fn the_config_written_reads_back() {
    let h = Home::new();
    // As a shell passes `--repo ~`: the path itself.
    let ran = h.run(&["--repo", h.home().to_str().unwrap(), "init"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert_eq!(
        fs::read_to_string(h.at(".config/homr/config.toml")).unwrap(),
        "# homr's settings\nrepo = \"~\"\n"
    );
    let ran = h.run(&["remote"]);
    assert_eq!(
        (ran.code, ran.out.as_str()),
        (EXIT_OK, "No remote yet: set one with homr remote <url>.\n")
    );

    let h = Home::new();
    fs::create_dir(h.at("work")).unwrap();
    let ran = h.run(&["--repo", "work/../dots", "init"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert_eq!(
        fs::read_to_string(h.at(".config/homr/config.toml")).unwrap(),
        "# homr's settings\nrepo = \"~/dots\"\n"
    );
    fs::remove_dir(h.at("work")).unwrap();
    assert_eq!(h.run(&["remote"]).code, EXIT_OK, "still found");
}

/// Finding 3: behind, the advice is git's own pull; with a push blocked,
/// no `homr push` is offered.
#[test]
fn status_advises_only_what_can_work() {
    let h = Home::new();
    let origin = pushed(&h);
    // Another machine pushes; this one fetches, and edits.
    let other = h.base.join("other");
    h.git(&h.base, &["clone", "-q", &origin, other.to_str().unwrap()]);
    fs::write(other.join("new"), "x").unwrap();
    h.git(&other, &["add", "new"]);
    h.git(&other, &["commit", "-qm", "new"]);
    h.git(&other, &["push", "-q"]);
    h.git(&h.at("dotfiles"), &["fetch", "-q"]);
    h.write("dotfiles/kitty/kitty.conf", "x");
    let ran = h.run(&["status"]);
    assert!(
        ran.out.contains(
            "  1 commit to pull from origin/main (git pull --ff-only), as of the last fetch\n  \
             1 change to commit:\n"
        ),
        "{}",
        ran.out
    );
    assert!(!ran.out.contains("homr refresh") && !ran.out.contains("homr push"));

    // Detached, with changes: no push offered either.
    h.git(&h.at("dotfiles"), &["checkout", "-q", "--detach"]);
    let ran = h.run(&["status"]);
    assert!(
        ran.out.contains("HEAD is detached") && ran.out.contains("  1 change to commit:\n"),
        "{}",
        ran.out
    );

    // Pushable: offered.
    h.git(&h.at("dotfiles"), &["checkout", "-q", "main"]);
    h.git(&h.at("dotfiles"), &["merge", "-q", "--ff-only"]);
    let ran = h.run(&["status"]);
    assert!(
        ran.out.contains("  1 change to commit (homr push):\n"),
        "{}",
        ran.out
    );
}

/// Finding 3: a remote that couldn't be read is warned about, not said to
/// be missing.
#[cfg(unix)]
#[test]
fn an_unreadable_remote_isnt_called_missing() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new();
    pushed(&h);
    let real = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap().trim().to_owned();
    let bin = h.base.join("bin");
    fs::create_dir(&bin).unwrap();
    let script = bin.join("git");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = remote.origin.url ]; then \
             echo broken >&2; exit 3; fi\ndone\nexec '{real}' \"$@\"\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    // As the git adapter's tests do: run it once, past "Text file busy".
    for _ in 0..100 {
        match Command::new(&script).arg("--version").output() {
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => break,
        }
    }
    let mut env = h.env();
    for (k, v) in &mut env.vars {
        if k == "PATH" {
            let mut path = bin.clone().into_os_string();
            path.push(":");
            path.push(&*v);
            *v = path;
        }
    }
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = homr::run(["homr", "status"], &env, &mut out, &mut err);
    let (out, err) = (
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    );
    assert_eq!(code, EXIT_OK, "{out}{err}");
    assert!(err.contains("the repository's remote is unknown"), "{err}");
    assert!(
        !out.contains("no remote yet") && !out.contains("origin:"),
        "{out}"
    );
}

/// Finding 4: past 20 changes, the rest are counted.
#[test]
fn many_changes_are_counted_past_twenty() {
    let h = Home::new();
    pushed(&h);
    for i in 0..21 {
        h.write(&format!("dotfiles/many/f{i:02}"), "x");
    }
    let ran = h.run(&["status"]);
    assert!(
        ran.out.contains("  21 changes to commit (homr push):\n"),
        "{}",
        ran.out
    );
    assert!(
        ran.out
            .contains("    new       many/f19\n    … and 1 more\n"),
        "{}",
        ran.out
    );
    assert!(!ran.out.contains("many/f20"), "{}", ran.out);
}
