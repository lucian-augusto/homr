//! `HomeFs` on real folders: a temporary root holding a home and a
//! repository, made canonical first (on macOS the temp folder is behind
//! `/var -> /private/var`).

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use homr_kernel::{PackageName, RelPath};

use super::*;
use crate::domain::{
    ConflictPolicy, LinkPlan, PackageFiles, PackageSpec, Target, plan_link, plan_unlink,
};

struct World {
    _tmp: tempfile::TempDir,
    base: PathBuf,
}

impl World {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        fs::create_dir_all(base.join("home/u")).unwrap();
        fs::create_dir_all(base.join("home/u/dotfiles")).unwrap();
        Self { _tmp: tmp, base }
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.base.join(rel)
    }

    fn file(&self, rel: &str) {
        let path = self.at(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, rel).unwrap();
    }

    fn dir(&self, rel: &str) {
        fs::create_dir_all(self.at(rel)).unwrap();
    }

    /// A link at `rel` whose text is `text` as given.
    fn link(&self, rel: &str, text: impl AsRef<Path>) {
        let path = self.at(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(text, path).unwrap();
    }

    fn fs(&self) -> HomeFs {
        self.fs_with_repo("home/u/dotfiles")
    }

    fn fs_with_repo(&self, repo: &str) -> HomeFs {
        HomeFs::new(self.at("home/u"), self.at(repo))
    }

    /// The plan for package `name` (implicit: `<repo>/<name>` into
    /// `~/.config/<name>`) with these files.
    fn plan(&self, fs: &HomeFs, name: &str, files: &[&str], policy: ConflictPolicy) -> LinkPlan {
        let ctx = fs.context().unwrap();
        let pkg = PackageFiles::new(
            PackageName::new(name).unwrap(),
            &PackageSpec::implicit(&PackageName::new(name).unwrap()),
            &ctx,
            files.iter().map(|f| RelPath::new(f).unwrap()).collect(),
        );
        plan_link(&[pkg], &ctx, policy, |p| fs.observe(p))
    }
}

fn hops(observed: &Observed) -> Vec<PathBuf> {
    match observed {
        Observed::Link { hops, .. } => hops.clone(),
        other => panic!("not a link: {other:?}"),
    }
}

// --- Hops: the exact ordered lists from the reviews of #8 -------------------

/// (a) `~/code -> /data/code`, the repository at `/data/code/dotfiles`,
/// `~/.config/foo -> ~/code/dotfiles/foo`, and `foo -> /data/shared`.
#[test]
fn hops_name_every_link_traversed_and_every_destination() {
    let w = World::new();
    w.dir("data/code/dotfiles");
    w.dir("data/shared");
    w.link("home/u/code", w.at("data/code"));
    w.link("data/code/dotfiles/foo", w.at("data/shared"));
    w.link("home/u/.config/foo", w.at("home/u/code/dotfiles/foo"));
    let fs = w.fs_with_repo("data/code/dotfiles");
    let observed = fs.observe(&w.at("home/u/.config/foo"));
    assert_eq!(
        hops(&observed),
        [
            w.at("home/u/code"),
            w.at("data/code/dotfiles/foo"),
            w.at("data/shared"),
        ]
    );
    assert!(matches!(
        observed,
        Observed::Link { resolved: Some(ref r), resolved_is_dir: true, .. } if *r == w.at("data/shared")
    ));
}

/// (b) The same, but the link reads `~/code/dotfiles/d/foo` and the
/// repository's directory `d` is a link to `/data/shared`.
#[test]
fn hops_name_a_repository_link_in_the_middle_of_a_path() {
    let w = World::new();
    w.dir("data/code/dotfiles");
    w.dir("data/shared/foo");
    w.link("home/u/code", w.at("data/code"));
    w.link("data/code/dotfiles/d", w.at("data/shared"));
    w.link("home/u/.config/foo", w.at("home/u/code/dotfiles/d/foo"));
    let fs = w.fs_with_repo("data/code/dotfiles");
    let observed = fs.observe(&w.at("home/u/.config/foo"));
    assert_eq!(
        hops(&observed),
        [
            w.at("home/u/code"),
            w.at("data/code/dotfiles/d"),
            w.at("data/shared/foo"),
        ]
    );
    // And so the planner refuses to go through it.
    let pkg_plan = {
        let ctx = fs.context().unwrap();
        let spec = PackageSpec {
            target: Target::parse("~/.config/foo").unwrap(),
            ..PackageSpec::implicit(&PackageName::new("x").unwrap())
        };
        let pkg = PackageFiles::new(
            PackageName::new("x").unwrap(),
            &spec,
            &ctx,
            vec![RelPath::new("a").unwrap()],
        );
        plan_link(&[pkg], &ctx, ConflictPolicy::Backup, |p| fs.observe(p))
    };
    assert!(
        matches!(
            pkg_plan.conflicts()[0].kind,
            crate::domain::ConflictKind::BlockedParent { .. }
        ),
        "{:?}",
        pkg_plan.conflicts()
    );
}

#[test]
fn a_relative_or_dangling_link_is_read_from_its_real_folder() {
    let w = World::new();
    w.file("home/u/dotfiles/x/a");
    w.link("home/u/.config/x/a", "../../dotfiles/x/a");
    w.link("home/u/.config/x/gone", "../../dotfiles/x/gone");
    let fs = w.fs();
    let live = fs.observe(&w.at("home/u/.config/x/a"));
    assert_eq!(hops(&live), [w.at("home/u/dotfiles/x/a")]);
    assert!(matches!(
        live,
        Observed::Link {
            resolved: Some(_),
            resolved_is_dir: false,
            ..
        }
    ));
    let dangling = fs.observe(&w.at("home/u/.config/x/gone"));
    assert_eq!(hops(&dangling), [w.at("home/u/dotfiles/x/gone")]);
    assert!(matches!(dangling, Observed::Link { resolved: None, .. }));
    // A loop leads nowhere.
    w.link("home/u/loop", "loop");
    assert!(matches!(
        fs.observe(&w.at("home/u/loop")),
        Observed::Link { resolved: None, .. }
    ));
}

#[test]
fn what_cannot_be_read_is_reported_as_such() {
    let w = World::new();
    w.file("home/u/locked/secret");
    let locked = w.at("home/u/locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read_dir(&locked).is_ok(); // root reads anything
    let observed = w.fs().observe(&locked.join("secret"));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    if !readable {
        assert_eq!(observed, Observed::Unreadable);
    }
    assert_eq!(w.fs().observe(&w.at("home/u/none")), Observed::Missing);
    w.file("home/u/plain");
    assert_eq!(
        w.fs().observe(&w.at("home/u/plain/below")),
        Observed::Missing
    );
}

// --- Applying ---------------------------------------------------------------

#[test]
fn links_are_made_and_what_was_there_moved_aside_or_adopted() {
    let w = World::new();
    w.file("home/u/dotfiles/kitty/kitty.conf");
    w.file("home/u/dotfiles/kitty/theme.conf");
    w.file("home/u/.config/kitty/kitty.conf"); // the user's own
    w.file("home/u/.config/kitty/kitty.conf.homr-backup"); // an old backup
    let fs = w.fs();
    let plan = w.plan(
        &fs,
        "kitty",
        &["kitty.conf", "theme.conf"],
        ConflictPolicy::Backup,
    );
    fs.apply(&plan.ready().unwrap()).unwrap();

    let target = w.at("home/u/.config/kitty/kitty.conf");
    assert_eq!(
        fs::read_link(&target).unwrap(),
        w.at("home/u/dotfiles/kitty/kitty.conf")
    );
    // The old backup is kept; the new one is next to it.
    assert_eq!(
        fs::read_to_string(w.at("home/u/.config/kitty/kitty.conf.homr-backup.1")).unwrap(),
        "home/u/.config/kitty/kitty.conf"
    );
    assert!(w.at("home/u/.config/kitty/kitty.conf.homr-backup").exists());
    assert!(fs::read_link(w.at("home/u/.config/kitty/theme.conf")).is_ok());

    // Adopting: the user's file replaces the package's copy.
    w.file("home/u/dotfiles/zsh/.zshrc");
    w.file("home/u/.config/zsh/.zshrc");
    fs::write(w.at("home/u/.config/zsh/.zshrc"), "mine").unwrap();
    let plan = w.plan(&fs, "zsh", &[".zshrc"], ConflictPolicy::Adopt);
    fs.apply(&plan.ready().unwrap()).unwrap();
    assert_eq!(
        fs::read_to_string(w.at("home/u/dotfiles/zsh/.zshrc")).unwrap(),
        "mine"
    );
    assert!(
        fs::symlink_metadata(w.at("home/u/.config/zsh/.zshrc"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    // The file on its way in (`.<name>.homr-adopt`) is gone.
    assert!(!w.at("home/u/dotfiles/zsh/..zshrc.homr-adopt").exists());
}

/// Nothing is ever overwritten: a file that appeared at the target after
/// the plan stays, and the error says how far applying got.
#[test]
fn a_target_that_appeared_since_the_plan_is_not_overwritten() {
    let w = World::new();
    w.file("home/u/dotfiles/kitty/a");
    w.file("home/u/dotfiles/kitty/b");
    let fs = w.fs();
    let ready = w
        .plan(&fs, "kitty", &["a", "b"], ConflictPolicy::Refuse)
        .ready()
        .unwrap();
    w.file("home/u/.config/kitty/b");
    let err = fs.apply(&ready).unwrap_err();
    assert!(
        matches!(&err, PackagesError::PartlyApplied { done: 1, total: 2, cause }
            if matches!(**cause, PackagesError::Changed { .. })),
        "{err:?}"
    );
    assert_eq!(
        fs::read_to_string(w.at("home/u/.config/kitty/b")).unwrap(),
        "home/u/.config/kitty/b"
    );

    // Moving aside checks again too: what is there now isn't what was seen.
    w.file("home/u/.config/kitty/c");
    w.file("home/u/dotfiles/kitty/c");
    let ready = w
        .plan(&fs, "kitty", &["c"], ConflictPolicy::Backup)
        .ready()
        .unwrap();
    fs::remove_file(w.at("home/u/.config/kitty/c")).unwrap();
    fs::create_dir(w.at("home/u/.config/kitty/c")).unwrap();
    assert!(fs.apply(&ready).is_err());
    assert!(w.at("home/u/.config/kitty/c").is_dir());
}

/// The planner refuses targets that differ only in case (`CaseOnly`), so
/// no ready plan holds them, and nothing is made. (`apply` keeps its own
/// check as a last line, which no planned `ReadyPlan` can reach.)
#[test]
fn targets_differing_only_in_case_are_refused_before_any_change() {
    let w = World::new();
    w.file("home/u/dotfiles/x/A");
    w.file("home/u/dotfiles/x/a");
    let fs = w.fs();
    let plan = w.plan(&fs, "x", &["A", "a"], ConflictPolicy::Refuse);
    assert!(
        matches!(
            plan.conflicts(),
            [c] if matches!(c.kind, crate::domain::ConflictKind::CaseOnly { .. })
        ),
        "{:?}",
        plan.conflicts()
    );
    assert!(plan.ready().is_err());
    assert!(!w.at("home/u/.config/x").exists(), "nothing was made");
}

// --- Removing ----------------------------------------------------------------

#[test]
fn removing_takes_the_link_and_the_folders_left_empty() {
    let w = World::new();
    w.file("home/u/dotfiles/nvim/lua/deep/a.lua");
    w.file("home/u/.config/nvim/keep");
    let fs = w.fs();
    let ready = w
        .plan(&fs, "nvim", &["lua/deep/a.lua"], ConflictPolicy::Refuse)
        .ready()
        .unwrap();
    fs.apply(&ready).unwrap();
    let ctx = fs.context().unwrap();
    let pkg = PackageFiles::new(
        PackageName::new("nvim").unwrap(),
        &PackageSpec::implicit(&PackageName::new("nvim").unwrap()),
        &ctx,
        vec![RelPath::new("lua/deep/a.lua").unwrap()],
    );
    let plan = plan_unlink(&[pkg], &ctx, |p| fs.observe(p));
    fs.remove(&plan.remove).unwrap();
    assert!(!w.at("home/u/.config/nvim/lua").exists());
    assert!(
        w.at("home/u/.config/nvim/keep").exists(),
        "the target folder stays"
    );
}

/// Review of #11, finding 4: between the plan and the removal, another
/// program pointed the link elsewhere. It survives.
#[test]
fn a_link_pointed_elsewhere_since_the_plan_survives() {
    let w = World::new();
    w.file("home/u/dotfiles/kitty/kitty.conf");
    w.file("home/u/other.conf");
    let fs = w.fs();
    let ready = w
        .plan(&fs, "kitty", &["kitty.conf"], ConflictPolicy::Refuse)
        .ready()
        .unwrap();
    fs.apply(&ready).unwrap();
    let ctx = fs.context().unwrap();
    let pkg = PackageFiles::new(
        PackageName::new("kitty").unwrap(),
        &PackageSpec::implicit(&PackageName::new("kitty").unwrap()),
        &ctx,
        vec![RelPath::new("kitty.conf").unwrap()],
    );
    let plan = plan_unlink(&[pkg], &ctx, |p| fs.observe(p));
    assert_eq!(plan.remove.len(), 1);

    let target = w.at("home/u/.config/kitty/kitty.conf");
    fs::remove_file(&target).unwrap();
    symlink(w.at("home/u/other.conf"), &target).unwrap();
    let err = fs.remove(&plan.remove).unwrap_err();
    assert!(
        matches!(err, PackagesError::PartlyApplied { done: 0, .. }),
        "{err:?}"
    );
    assert_eq!(fs::read_link(&target).unwrap(), w.at("home/u/other.conf"));
}

// --- Scanning ------------------------------------------------------------------

#[test]
fn the_scan_finds_links_but_follows_none_and_skips_the_repository() {
    let w = World::new();
    w.dir("elsewhere/inner");
    w.link("elsewhere/inner/hidden", "/nowhere");
    w.link("home/u/.config/kitty/a", "/nowhere/a");
    w.link("home/u/.config/kitty/sub/b", "/nowhere/b");
    w.link("home/u/.config/kitty/dirlink", w.at("elsewhere"));
    w.link("home/u/dotfiles/in-repo", "/nowhere/c");
    w.file("home/u/.config/kitty/plain");
    let fs = w.fs();
    let scan = fs.links_below(&w.at("home/u/.config/kitty")).unwrap();
    assert!(scan.complete);
    assert_eq!(
        scan.links,
        [
            w.at("home/u/.config/kitty/a"),
            w.at("home/u/.config/kitty/dirlink"),
            w.at("home/u/.config/kitty/sub/b"),
        ]
    );
    // From `$HOME`: the repository (`~/dotfiles`) isn't entered.
    let scan = fs.links_below(&w.at("home/u")).unwrap();
    assert!(!scan.links.contains(&w.at("home/u/dotfiles/in-repo")));
    assert!(
        fs.links_below(&w.at("home/u/none"))
            .unwrap()
            .links
            .is_empty()
    );
}

// --- Review of #12 -------------------------------------------------------------

/// Finding 2: a scan that would start in the repository (through the
/// target's own link, or a linked parent) finds nothing there; one that
/// can't look says so.
#[test]
fn the_scan_never_starts_in_the_repository_and_says_when_it_could_not_look() {
    let w = World::new();
    w.link("home/u/dotfiles/nvim/x", "/nowhere");
    w.link("home/u/dotfiles/.config/y/z", "/nowhere");
    w.link("home/u/.config/nvim", w.at("home/u/dotfiles/nvim"));
    w.link("home/u/.cfg", w.at("home/u/dotfiles/.config"));
    let fs = w.fs();
    for dir in ["home/u/.config/nvim", "home/u/.cfg/y"] {
        let scan = fs.links_below(&w.at(dir)).unwrap();
        assert!(scan.links.is_empty(), "{dir}: {:?}", scan.links);
    }
    w.dir("home/u/.config/locked/inner");
    let locked = w.at("home/u/.config/locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read_dir(&locked).is_ok();
    // The folder itself can't be read; one below it can't even be reached.
    let scan = fs.links_below(&locked);
    let below = fs.links_below(&locked.join("inner"));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    if !readable {
        assert!(!scan.unwrap().complete, "it couldn't look");
        assert!(!below.unwrap().complete, "it couldn't reach it");
    }
}

/// Finding 3: adopting fails when the package's copy turned into a folder
/// after the plan; the user's file is back in place, and nothing is left
/// in the repository.
#[test]
fn a_failed_adoption_puts_the_file_back() {
    let w = World::new();
    w.file("home/u/dotfiles/zsh/.zshrc");
    w.file("home/u/.config/zsh/.zshrc");
    fs::write(w.at("home/u/.config/zsh/.zshrc"), "mine").unwrap();
    let fs = w.fs();
    let ready = w
        .plan(&fs, "zsh", &[".zshrc"], ConflictPolicy::Adopt)
        .ready()
        .unwrap();
    fs::remove_file(w.at("home/u/dotfiles/zsh/.zshrc")).unwrap();
    fs::create_dir(w.at("home/u/dotfiles/zsh/.zshrc")).unwrap();
    fs::write(w.at("home/u/dotfiles/zsh/.zshrc/inside"), "").unwrap();
    assert!(fs.apply(&ready).is_err());
    assert_eq!(
        fs::read_to_string(w.at("home/u/.config/zsh/.zshrc")).unwrap(),
        "mine"
    );
    assert!(!w.at("home/u/dotfiles/zsh/..zshrc.homr-adopt").exists());
}

/// Finding 4: the copy across disks is private while it is written, then
/// takes the original's mode.
#[test]
fn a_copy_is_private_until_its_mode_is_set() {
    let w = World::new();
    let fresh = new_private_file(&w.at("fresh")).unwrap();
    assert_eq!(
        fresh.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    for mode in [0o600, 0o644] {
        let from = w.at(&format!("from-{mode:o}"));
        fs::write(&from, "token").unwrap();
        fs::set_permissions(&from, fs::Permissions::from_mode(mode)).unwrap();
        let to = w.at(&format!("to-{mode:o}"));
        copy_new(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "token");
        assert_eq!(
            fs::metadata(&to).unwrap().permissions().mode() & 0o777,
            mode
        );
        assert!(copy_new(&from, &to).is_err(), "never over an existing file");
    }
}

// --- Review of #12, round 2 ----------------------------------------------------

/// Finding 1: a copy that fails never deletes a file it didn't make, and
/// deletes the partial one it did.
#[test]
fn a_failed_copy_deletes_only_its_own_file() {
    let w = World::new();
    let from = w.at("from");
    fs::write(&from, "mine").unwrap();
    let theirs = w.at("theirs");
    fs::write(&theirs, "someone else's").unwrap();
    // The destination exists; the source can't be read.
    assert!(copy_new(&from, &theirs).is_err());
    assert!(copy_new(&w.at("no-such-file"), &theirs).is_err());
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "someone else's");
    // A folder opens, but can't be read: the copy made is deleted.
    w.dir("a-folder");
    let partial = w.at("partial");
    assert!(copy_new(&w.at("a-folder"), &partial).is_err());
    assert!(!partial.exists(), "the partial copy was deleted");
}

/// Finding 2: an adoption blocked by an earlier one's leftover names the
/// leftover, and leaves both files alone.
#[test]
fn an_adoption_blocked_by_a_leftover_names_it() {
    let w = World::new();
    w.file("home/u/dotfiles/zsh/.zshrc");
    fs::write(w.at("home/u/dotfiles/zsh/..zshrc.homr-adopt"), "earlier").unwrap();
    fs::create_dir_all(w.at("home/u/.config/zsh")).unwrap();
    fs::write(w.at("home/u/.config/zsh/.zshrc"), "mine").unwrap();
    let fs = w.fs();
    let ready = w
        .plan(&fs, "zsh", &[".zshrc"], ConflictPolicy::Adopt)
        .ready()
        .unwrap();
    let message = fs.apply(&ready).unwrap_err().to_string();
    assert!(message.contains("..zshrc.homr-adopt"), "{message}");
    assert_eq!(
        fs::read_to_string(w.at("home/u/.config/zsh/.zshrc")).unwrap(),
        "mine"
    );
    assert_eq!(
        fs::read_to_string(w.at("home/u/dotfiles/zsh/..zshrc.homr-adopt")).unwrap(),
        "earlier"
    );
}

// --- Review of #12, round 5 ----------------------------------------------------

/// Finding 1: adopting a file hard-linked to the package's copy: `rename`
/// between two names of one file does nothing, so the temporary name is
/// removed by hand; the link works and nothing is left behind.
#[test]
fn adopting_a_hard_link_to_the_packages_copy_leaves_nothing_behind() {
    let w = World::new();
    w.file("home/u/dotfiles/zsh/.zshrc");
    fs::create_dir_all(w.at("home/u/.config/zsh")).unwrap();
    fs::hard_link(
        w.at("home/u/dotfiles/zsh/.zshrc"),
        w.at("home/u/.config/zsh/.zshrc"),
    )
    .unwrap();
    let fs = w.fs();
    let ready = w
        .plan(&fs, "zsh", &[".zshrc"], ConflictPolicy::Adopt)
        .ready()
        .unwrap();
    fs.apply(&ready).unwrap();
    assert!(
        !w.at("home/u/dotfiles/zsh/..zshrc.homr-adopt").exists(),
        "no leftover"
    );
    assert_eq!(
        fs::read_link(w.at("home/u/.config/zsh/.zshrc")).unwrap(),
        w.at("home/u/dotfiles/zsh/.zshrc")
    );
    assert_eq!(
        fs::read_to_string(w.at("home/u/.config/zsh/.zshrc")).unwrap(),
        "home/u/dotfiles/zsh/.zshrc"
    );
}
