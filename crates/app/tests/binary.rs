//! The `homr` binary itself, run as a process with `HOME`, `XDG_CONFIG_HOME`
//! and `XDG_STATE_HOME` in a temporary folder and nothing else from the
//! environment: real exit codes, real stdout and stderr, a real pipe.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Home {
    _tmp: tempfile::TempDir,
    base: PathBuf,
}

impl Home {
    /// `~/dotfiles` with `kitty`, and `zsh` (target `~`).
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let me = Self { _tmp: tmp, base };
        me.write("home/dotfiles/kitty/kitty.conf", "font_size 12");
        me.write("home/dotfiles/zsh/.zshrc", "the repo's");
        me.write(
            "home/dotfiles/homr.toml",
            "[packages.zsh]\ntarget = \"~\"\n",
        );
        me
    }

    fn home(&self) -> PathBuf {
        self.base.join("home")
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.home().join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.base.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// `homr` with only the variables homr reads, all in the temporary
    /// folder: the developer's own config and state never leak in.
    fn homr(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_homr"));
        command
            .args(args)
            .env_clear()
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.base.join("config"))
            .env("XDG_STATE_HOME", self.base.join("state"))
            // git, with a configuration of the test's own.
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_GLOBAL", self.base.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(self.home());
        command
    }

    fn run(&self, args: &[&str]) -> Ran {
        Ran::from(self.homr(args).output().unwrap())
    }
}

#[derive(Debug)]
struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

impl From<Output> for Ran {
    fn from(output: Output) -> Self {
        Self {
            code: output.status.code(),
            out: String::from_utf8(output.stdout).unwrap(),
            err: String::from_utf8(output.stderr).unwrap(),
        }
    }
}

/// The roadmap's demo: a home linked by hand (as `ln -s` or stow leave it,
/// relative) shows as linked; `link --backup` moves an old file aside.
#[test]
fn a_home_linked_by_hand_is_picked_up() {
    let h = Home::new();
    symlink("dotfiles/zsh/.zshrc", h.at(".zshrc")).unwrap();
    h.write("home/.config/kitty/kitty.conf", "my old kitty");

    let ran = h.run(&["status"]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert!(
        ran.out.contains("zsh → ~\n  linked    .zshrc"),
        "{}",
        ran.out
    );
    assert!(
        ran.out.contains("conflict  kitty.conf: a file is there"),
        "{}",
        ran.out
    );

    let ran = h.run(&["link", "kitty", "--backup"]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert_eq!(
        ran.out,
        "Linked 1 file:\n  kitty  ~/.config/kitty/kitty.conf (moved a file aside first)\n"
    );
    assert_eq!(ran.err, "");
    assert_eq!(
        fs::read_to_string(h.at(".config/kitty/kitty.conf.homr-backup")).unwrap(),
        "my old kitty"
    );
    assert_eq!(
        fs::read_link(h.at(".config/kitty/kitty.conf")).unwrap(),
        h.at("dotfiles/kitty/kitty.conf")
    );
    // The hand-made link was left as it was.
    assert_eq!(
        fs::read_link(h.at(".zshrc")).unwrap(),
        Path::new("dotfiles/zsh/.zshrc")
    );
    // The selection is in $XDG_STATE_HOME.
    let state = fs::read_to_string(h.base.join("state/homr/state.toml")).unwrap();
    assert!(state.contains("kitty"), "{state}");
}

#[test]
fn exit_codes_and_where_each_line_goes() {
    let h = Home::new();
    h.write("home/.zshrc", "mine");
    h.write("home/dotfiles/bad name/x", "");

    let ran = h.run(&["list"]);
    assert_eq!(ran.code, Some(0));
    assert!(ran.out.contains("zsh    1 conflict"), "{}", ran.out);
    assert!(!ran.out.contains("warning"), "warnings aren't on stdout");
    assert_eq!(
        ran.err,
        "homr: warning: bad name/ is not a package: package name \"bad name\" is not valid: only letters, digits, '.', '_' and '-' are allowed\n"
    );

    // Conflicts: 1, nothing changed.
    let ran = h.run(&["link", "zsh"]);
    assert_eq!(ran.code, Some(1), "{ran:?}");
    assert!(
        ran.out.starts_with("Nothing changed: 1 conflict."),
        "{}",
        ran.out
    );
    assert_eq!(fs::read_to_string(h.at(".zshrc")).unwrap(), "mine");

    // An error: 1, on stderr only.
    let ran = h.run(&["link", "nope"]);
    assert_eq!((ran.code, ran.out.as_str()), (Some(1), ""));
    assert_eq!(
        ran.err,
        "homr: error: no package named nope in the repository\n"
    );

    // A command line homr can't read: 2, on stderr only.
    let ran = h.run(&["link", "zsh", "--backup", "--adopt"]);
    assert_eq!((ran.code, ran.out.as_str()), (Some(2), ""));
    assert!(
        ran.err
            .starts_with("error: the argument '--backup' cannot be used with '--adopt'"),
        "{}",
        ran.err
    );

    // Help and version: 0, on stdout.
    for args in [&["--help"][..], &[]] {
        let ran = h.run(args);
        assert_eq!((ran.code, ran.err.as_str()), (Some(0), ""), "{args:?}");
        assert!(
            ran.out.starts_with("Keep your dotfiles"),
            "{args:?}: {}",
            ran.out
        );
    }
    let ran = h.run(&["--version"]);
    assert_eq!((ran.code, ran.err.as_str()), (Some(0), ""));
    assert_eq!(ran.out, concat!("homr ", env!("CARGO_PKG_VERSION"), "\n"));
}

#[test]
fn without_home_nothing_is_done() {
    let h = Home::new();
    let ran = Ran::from(
        h.homr(&["link", "kitty"])
            .env_remove("HOME")
            .output()
            .unwrap(),
    );
    assert_eq!((ran.code, ran.out.as_str()), (Some(1), ""));
    assert_eq!(ran.err, "homr: error: $HOME isn't set\n");
    assert!(!h.at(".config").exists());
}

#[test]
fn the_config_file_names_the_repository() {
    let h = Home::new();
    fs::rename(h.at("dotfiles"), h.base.join("elsewhere")).unwrap();
    let ran = h.run(&["list"]);
    assert_eq!(ran.code, Some(1));
    assert!(ran.err.contains("doesn't exist"), "{}", ran.err);
    h.write(
        "config/homr/config.toml",
        &format!("repo = {:?}\n", h.base.join("elsewhere")),
    );
    let ran = h.run(&["list"]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert!(ran.out.contains("kitty"), "{}", ran.out);
}

/// Run with stdout a pipe whose reader is already gone: every write to it
/// fails, so a closed pipe is certain (`homr … | head -1`, when `head` has
/// left).
fn with_closed_stdout(h: &Home, args: &[&str]) -> Ran {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    Ran::from(h.homr(args).stdout(writer).output().unwrap())
}

/// A reader that goes away: homr stops quietly, with its own exit code,
/// and doesn't panic. Warnings still reach stderr.
#[test]
fn a_closed_pipe_stops_quietly() {
    let h = Home::new();
    h.write("home/dotfiles/bad name/x", "");
    let ran = with_closed_stdout(&h, &["list"]);
    assert_eq!(ran.code, Some(0), "{ran:?}");
    assert!(
        ran.err
            .starts_with("homr: warning: bad name/ is not a package"),
        "only the warning: {}",
        ran.err
    );
    assert_eq!(ran.err.lines().count(), 1, "{}", ran.err);
}

/// Review of #16 (note): `link` with stdout closed still makes its links
/// and exits 0; a conflict still exits 1 and changes nothing.
#[test]
fn link_with_a_closed_pipe_keeps_its_result() {
    let h = Home::new();
    let ran = with_closed_stdout(&h, &["link", "kitty"]);
    assert_eq!((ran.code, ran.err.as_str()), (Some(0), ""), "{ran:?}");
    assert!(
        fs::read_link(h.at(".config/kitty/kitty.conf")).is_ok(),
        "linked"
    );

    h.write("home/.zshrc", "mine");
    let ran = with_closed_stdout(&h, &["link", "zsh"]);
    assert_eq!((ran.code, ran.err.as_str()), (Some(1), ""), "{ran:?}");
    assert_eq!(fs::read_to_string(h.at(".zshrc")).unwrap(), "mine");
}
