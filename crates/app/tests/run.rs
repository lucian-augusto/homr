//! The app whole, through `homr::run`: a temporary `$HOME` with its
//! repository, config and state folders.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use homr::{EXIT_FAILED, EXIT_OK, EXIT_USAGE, Env};

/// What git needs, and a git configuration of the test's own (identity,
/// `main`), so the developer's never leaks in.
fn git_env(home: &std::path::Path) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let config = home.parent().unwrap().join("gitconfig");
    if !config.exists() {
        fs::write(
            &config,
            "[user]\n\tname = Tester\n\temail = t@example.com\n[init]\n\tdefaultBranch = main\n",
        )
        .unwrap();
    }
    let mut vars = vec![
        ("HOME".into(), home.as_os_str().to_owned()),
        ("GIT_CONFIG_GLOBAL".into(), config.into_os_string()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
    ];
    if let Some(path) = std::env::var_os("PATH") {
        vars.push(("PATH".into(), path));
    }
    vars
}

struct Home {
    _tmp: tempfile::TempDir,
    home: PathBuf,
}

/// What a run printed, and its exit code.
#[derive(Debug)]
struct Ran {
    code: u8,
    out: String,
    err: String,
}

impl Home {
    /// `~/dotfiles` with `kitty` and `zsh` (target `~`), and a `work`
    /// profile of both.
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(tmp.path()).unwrap().join("home");
        let me = Self { _tmp: tmp, home };
        me.write("dotfiles/kitty/kitty.conf", "font_size 12");
        me.write("dotfiles/zsh/.zshrc", "the repo's");
        me.write(
            "dotfiles/homr.toml",
            "[packages.zsh]\ntarget = \"~\"\n\n[profiles.work]\npackages = [\"kitty\", \"zsh\"]\n",
        );
        me
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.home.join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.at(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn env(&self) -> Env {
        Env {
            home: Some(self.home.clone()),
            config_home: None,
            state_home: None,
            cwd: Some(self.home.clone()),
            vars: git_env(&self.home),
        }
    }

    fn run_in(&self, env: &Env, args: &[&str]) -> Ran {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = homr::run(
            std::iter::once("homr").chain(args.iter().copied()),
            env,
            &mut out,
            &mut err,
        );
        Ran {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    fn run(&self, args: &[&str]) -> Ran {
        self.run_in(&self.env(), args)
    }

    fn link_of(&self, rel: &str) -> Option<PathBuf> {
        fs::read_link(self.at(rel)).ok()
    }
}

#[test]
fn link_then_list_then_unlink() {
    let h = Home::new();
    let ran = h.run(&["link", "kitty"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert_eq!(
        ran.out,
        "Linked 1 file:\n  kitty  ~/.config/kitty/kitty.conf\n"
    );
    assert_eq!(
        h.link_of(".config/kitty/kitty.conf").unwrap(),
        h.at("dotfiles/kitty/kitty.conf")
    );

    let ran = h.run(&["list"]);
    assert_eq!(ran.code, EXIT_OK);
    assert!(ran.out.contains("* kitty  linked"), "{}", ran.out);
    assert!(ran.out.contains("  zsh    not linked"), "{}", ran.out);
    assert!(
        // Review of #15 round 2, finding 1: the legend stands apart.
        ran.out.ends_with("\n\n* selected on this machine\n"),
        "{}",
        ran.out
    );

    let ran = h.run(&["unlink", "kitty"]);
    assert_eq!(ran.code, EXIT_OK);
    assert_eq!(
        ran.out,
        "Removed 1 link:\n  kitty  ~/.config/kitty/kitty.conf\n"
    );
    assert!(h.link_of(".config/kitty/kitty.conf").is_none());
    assert!(!h.run(&["list"]).out.contains('*'));
}

#[test]
fn a_conflict_changes_nothing_and_fails() {
    let h = Home::new();
    h.write(".zshrc", "mine");
    for args in [&["link", "kitty", "zsh"][..], &["link", "zsh", "--dry-run"]] {
        let ran = h.run(args);
        assert_eq!(ran.code, EXIT_FAILED, "{args:?}: {ran:?}");
        assert!(ran.out.contains("1 conflict"), "{}", ran.out);
        assert!(
            ran.out
                .contains("zsh  ~/.zshrc: a file is already there  [--backup or --adopt]"),
            "{}",
            ran.out
        );
    }
    assert_eq!(fs::read_to_string(h.at(".zshrc")).unwrap(), "mine");
    assert!(
        h.link_of(".config/kitty/kitty.conf").is_none(),
        "kitty wasn't linked either"
    );
}

#[test]
fn backup_and_adopt() {
    let h = Home::new();
    h.write(".zshrc", "mine");
    let ran = h.run(&["link", "zsh", "--backup", "--dry-run"]);
    assert_eq!(ran.code, EXIT_OK);
    assert!(ran.out.contains("Would link 1 file:"), "{}", ran.out);
    assert!(
        ran.out.contains("(would move a file aside first)"),
        "{}",
        ran.out
    );
    assert_eq!(
        fs::read_to_string(h.at(".zshrc")).unwrap(),
        "mine",
        "a dry run"
    );

    let ran = h.run(&["link", "zsh", "--backup"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(
        ran.out.contains("(moved a file aside first)"),
        "{}",
        ran.out
    );
    assert_eq!(
        fs::read_to_string(h.at(".zshrc.homr-backup")).unwrap(),
        "mine"
    );
    assert_eq!(fs::read_to_string(h.at(".zshrc")).unwrap(), "the repo's");

    h.write(".config/kitty/kitty.conf", "my kitty");
    let ran = h.run(&["link", "kitty", "--adopt"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(ran.out.contains("(adopted"), "{}", ran.out);
    assert_eq!(
        fs::read_to_string(h.at("dotfiles/kitty/kitty.conf")).unwrap(),
        "my kitty"
    );
}

#[test]
fn apply_a_profile_then_the_selection() {
    let h = Home::new();
    let ran = h.run(&["profiles"]);
    assert_eq!(ran.out, "work: kitty, zsh\n");
    let ran = h.run(&["apply", "--profile", "work"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(ran.out.starts_with("Linked 2 files:"), "{}", ran.out);
    let ran = h.run(&["apply"]);
    assert_eq!(ran.out, "Nothing to do: 2 files already linked.\n");
}

#[test]
fn status_shows_each_file_and_filters_names() {
    let h = Home::new();
    h.write("dotfiles/kitty/a\u{1b}[2Jb\u{202e}.conf", "");
    symlink("/etc/passwd", h.at("dotfiles/kitty/sneaky")).unwrap();
    h.run(&["link", "kitty"]);
    let ran = h.run(&["status", "kitty"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert_eq!(
        ran.out,
        "kitty → ~/.config/kitty (selected)\n  \
         linked    a[2Jb.conf\n  \
         linked    kitty.conf\n  \
         skipped   sneaky: a symbolic link inside the repository (not followed)\n"
    );
    assert!(!ran.out.contains('\u{1b}') && !ran.out.contains('\u{202e}'));
}

#[test]
fn the_repository_comes_from_the_flag_or_the_config() {
    let h = Home::new();
    fs::rename(h.at("dotfiles"), h.at("code/dots")).unwrap_or_else(|_| {
        fs::create_dir_all(h.at("code")).unwrap();
        fs::rename(h.at("dotfiles"), h.at("code/dots")).unwrap();
    });
    let ran = h.run(&["list"]);
    assert_eq!(ran.code, EXIT_FAILED);
    assert!(ran.err.contains("doesn't exist"), "{}", ran.err);

    // Relative to the working directory.
    assert_eq!(h.run(&["--repo", "code/dots", "list"]).code, EXIT_OK);
    assert_eq!(h.run(&["list", "--repo", "code/dots"]).code, EXIT_OK);

    h.write(".config/homr/config.toml", "repo = \"~/code/dots\"\n");
    assert_eq!(h.run(&["list"]).code, EXIT_OK);

    // $XDG_CONFIG_HOME's config instead.
    h.write("xdg/homr/config.toml", "repo = \"~/nowhere\"\n");
    let mut env = h.env();
    env.config_home = Some(h.at("xdg"));
    assert!(h.run_in(&env, &["list"]).err.contains("nowhere"));
}

#[test]
fn the_selection_lives_in_the_state_folder() {
    let h = Home::new();
    let mut env = h.env();
    env.state_home = Some(h.at("state"));
    assert_eq!(h.run_in(&env, &["link", "kitty"]).code, EXIT_OK);
    let state = fs::read_to_string(h.at("state/homr/state.toml")).unwrap();
    assert!(state.contains("kitty"), "{state}");
    assert!(!h.at(".local/state/homr/state.toml").exists());
    assert!(
        !h.at("dotfiles").join("state.toml").exists(),
        "never in the repository"
    );
}

#[test]
fn errors_are_one_filtered_line_with_their_cause_once() {
    let h = Home::new();
    let one_clean_line = |ran: &Ran| {
        assert_eq!(ran.code, EXIT_FAILED, "{ran:?}");
        assert_eq!(ran.out, "");
        assert_eq!(ran.err.lines().count(), 1, "{}", ran.err);
        assert!(
            !ran.err.trim_end().chars().any(char::is_control),
            "{:?}",
            ran.err
        );
    };

    h.write("dotfiles/homr.toml", "[packages.x]\ntargte = \"~\"\n");
    let ran = h.run(&["list"]);
    one_clean_line(&ran);
    let expected = "homr: error: homr.toml: line 2, column 1: unknown field `targte`";
    assert!(ran.err.starts_with(expected), "{}", ran.err);
    assert_eq!(ran.err.matches("unknown field").count(), 1, "{}", ran.err);

    // A value the message quotes (TOML's own escape, for an escape
    // character): filtered.
    h.write(
        "dotfiles/homr.toml",
        "[packages.x]\nos = [\"\\u001b[2Jwin\"]\n",
    );
    let ran = h.run(&["list"]);
    one_clean_line(&ran);
    assert!(ran.err.contains("[2Jwin"), "{:?}", ran.err);

    h.write("dotfiles/homr.toml", "");
    let ran = h.run(&["link", "nope"]);
    one_clean_line(&ran);
    assert_eq!(
        ran.err,
        "homr: error: no package named nope in the repository\n"
    );

    let mut env = h.env();
    env.home = None;
    let ran = h.run_in(&env, &["list"]);
    one_clean_line(&ran);
    assert_eq!(ran.err, "homr: error: $HOME isn't set\n");
}

#[test]
fn help_version_and_usage() {
    let h = Home::new();
    for args in [&[][..], &["--help"], &["help"]] {
        let ran = h.run(args);
        assert_eq!(ran.code, EXIT_OK, "{args:?}");
        assert!(ran.out.contains("Usage: homr"), "{args:?}: {}", ran.out);
        assert!(ran.out.contains("Exit status:"), "{args:?}");
    }
    let ran = h.run(&["--version"]);
    assert_eq!(
        (ran.code, ran.out.as_str()),
        (EXIT_OK, concat!("homr ", env!("CARGO_PKG_VERSION"), "\n"))
    );

    let ran = h.run(&["link", "zsh", "--backup", "--adopt"]);
    assert_eq!(ran.code, EXIT_USAGE);
    assert_eq!(ran.out, "");
    assert!(ran.err.contains("cannot be used with"), "{}", ran.err);
    // clap quotes what was typed: filtered, line by line.
    let ran = h.run(&["l\u{1b}[2Jnk"]);
    assert_eq!(ran.code, EXIT_USAGE);
    assert!(
        ran.err.contains("'l[2Jnk'") && !ran.err.contains('\u{1b}'),
        "{:?}",
        ran.err
    );
}

// --- Review of #15 ---------------------------------------------------------------

/// Finding 1: whatever a value holds, no line reaches the terminal with an
/// escape or a bidi control: a folder name, a target, a warning.
#[test]
fn nothing_reaches_the_terminal_unfiltered() {
    let h = Home::new();
    h.write("dotfiles/evil\u{1b}[2J\u{202e}/x", "");
    h.write(
        "dotfiles/homr.toml",
        "[packages.kitty]\ntarget = \"~/.config/\\u001b[2Jk\\u202Ey\"\n\n\
         [profiles.work]\npackages = [\"kitty\"]\n",
    );
    let clean = |text: &str| {
        !text
            .chars()
            .any(|c| (c.is_control() && c != '\n') || c == '\u{202e}')
    };
    for args in [
        &["list"][..],
        &["status"],
        &["profiles"],
        &["link", "kitty", "--dry-run"],
    ] {
        let ran = h.run(args);
        assert_eq!(ran.code, EXIT_OK, "{args:?}: {ran:?}");
        assert!(clean(&ran.out) && clean(&ran.err), "{args:?}: {ran:?}");
    }
    let ran = h.run(&["list"]);
    assert!(ran.out.contains("~/.config/[2Jky"), "{}", ran.out);
    assert!(
        ran.err.contains("homr: warning: evil[2J/ is not a package"),
        "{}",
        ran.err
    );
}

/// A writer that always fails, as a closed pipe or a full disk does.
struct Failing(std::io::ErrorKind);

impl std::io::Write for Failing {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(self.0.into())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Finding 2: a report that can't be printed doesn't turn a done command
/// into a failed one. A closed pipe stops quietly; another error is said.
#[test]
fn a_report_that_cannot_be_printed_keeps_the_exit_code() {
    let h = Home::new();
    let run = |kind, args: &[&str]| {
        let mut err = Vec::new();
        let code = homr::run(
            std::iter::once("homr").chain(args.iter().copied()),
            &h.env(),
            &mut Failing(kind),
            &mut err,
        );
        (code, String::from_utf8(err).unwrap())
    };
    let (code, err) = run(std::io::ErrorKind::BrokenPipe, &["link", "kitty"]);
    assert_eq!((code, err.as_str()), (EXIT_OK, ""));
    assert!(
        h.link_of(".config/kitty/kitty.conf").is_some(),
        "the link was made"
    );

    let (code, err) = run(std::io::ErrorKind::StorageFull, &["link", "zsh"]);
    assert_eq!(code, EXIT_OK);
    assert!(
        err.starts_with("homr: the command finished, but its report couldn't be printed"),
        "{err}"
    );
    assert!(h.link_of(".zshrc").is_some());

    // A refused plan keeps its own code too.
    h.write("dotfiles/kitty/other.conf", "");
    h.write(".config/kitty/other.conf", "mine");
    let (code, _) = run(std::io::ErrorKind::BrokenPipe, &["link", "kitty"]);
    assert_eq!(code, EXIT_FAILED);
}

/// Finding 6: adopting in a dry run says so, and changes neither file.
#[test]
fn adopt_in_a_dry_run_changes_nothing() {
    let h = Home::new();
    h.write(".config/kitty/kitty.conf", "my kitty");
    let ran = h.run(&["link", "kitty", "--adopt", "--dry-run"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert!(ran.out.contains("Would link 1 file:"), "{}", ran.out);
    assert!(
        ran.out
            .contains("(would adopt: your file would replace the package's copy)"),
        "{}",
        ran.out
    );
    assert_eq!(
        fs::read_to_string(h.at(".config/kitty/kitty.conf")).unwrap(),
        "my kitty"
    );
    assert_eq!(
        fs::read_to_string(h.at("dotfiles/kitty/kitty.conf")).unwrap(),
        "font_size 12"
    );
}

/// Note: a relative `--repo` with `..` links to the repository's real path.
#[test]
fn a_relative_repo_with_dots_links_to_the_real_path() {
    let h = Home::new();
    let mut env = h.env();
    env.cwd = Some(h.at("dotfiles/zsh"));
    let ran = h.run_in(&env, &["--repo", "../../dotfiles", "link", "kitty"]);
    assert_eq!(ran.code, EXIT_OK, "{ran:?}");
    assert_eq!(
        h.link_of(".config/kitty/kitty.conf").unwrap(),
        h.at("dotfiles/kitty/kitty.conf")
    );
}

/// Round 2, findings 2 and 3: a read-only command whose report is cut short
/// (but not by a closed pipe) fails, as its report is its result; warnings
/// still reach stderr after stdout fails.
#[test]
fn a_read_only_report_cut_short_fails_and_warnings_still_go_out() {
    let h = Home::new();
    h.write("dotfiles/bad name/x", "");
    let run = |kind, args: &[&str]| {
        let mut err = Vec::new();
        let code = homr::run(
            std::iter::once("homr").chain(args.iter().copied()),
            &h.env(),
            &mut Failing(kind),
            &mut err,
        );
        (code, String::from_utf8(err).unwrap())
    };
    for args in [&["list"][..], &["status"], &["profiles"]] {
        let (code, err) = run(std::io::ErrorKind::StorageFull, args);
        assert_eq!(code, EXIT_FAILED, "{args:?}");
        assert!(
            err.contains("homr: error: the report couldn't be printed"),
            "{args:?}: {err}"
        );
        let (code, _) = run(std::io::ErrorKind::BrokenPipe, args);
        assert_eq!(code, EXIT_OK, "{args:?}: a closed pipe is no failure");
    }
    let (_, err) = run(std::io::ErrorKind::BrokenPipe, &["list"]);
    assert!(
        err.contains("homr: warning: bad name/ is not a package"),
        "{err}"
    );
}
