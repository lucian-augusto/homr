//! `RepoSource` on real folders.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use homr_kernel::{PackageName, RelPath};

use super::*;
use crate::domain::{Glob, Target};

struct Repo {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Repo {
    fn new(files: &[&str]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        for f in files {
            let path = root.join(f);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, f).unwrap();
        }
        Self { _tmp: tmp, root }
    }

    fn source(&self) -> RepoSource {
        RepoSource::new(&self.root)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
}

fn name(s: &str) -> PackageName {
    PackageName::new(s).unwrap()
}

fn rel(s: &str) -> RelPath {
    RelPath::new(s).unwrap()
}

fn with_source(source: &str) -> PackageSpec {
    PackageSpec {
        source: Some(rel(source)),
        ..PackageSpec::implicit(&name("x"))
    }
}

fn files(listing: &Listing) -> Vec<&str> {
    listing.files.iter().map(RelPath::as_str).collect()
}

fn skipped(listing: &Listing) -> Vec<(&str, SkipReason)> {
    listing
        .skipped
        .iter()
        .map(|s| (s.path.as_str(), s.reason))
        .collect()
}

#[test]
fn a_package_is_walked_without_git_ignored_names_or_links() {
    let repo = Repo::new(&[
        "kitty/kitty.conf",
        "kitty/themes/dark.conf",
        "kitty/old.bak",
        "kitty/.git/config",
        "kitty/.DS_Store",
    ]);
    symlink("/etc/passwd", repo.path("kitty/evil")).unwrap();
    symlink(repo.path("kitty/themes"), repo.path("kitty/themes-link")).unwrap();
    let spec = PackageSpec {
        ignore: vec![Glob::new("*.bak").unwrap()],
        ..PackageSpec::implicit(&name("kitty"))
    };
    let listing = repo.source().files(&spec).unwrap();
    assert_eq!(files(&listing), ["kitty.conf", "themes/dark.conf"]);
    assert_eq!(
        skipped(&listing),
        [
            ("evil", SkipReason::SymlinkInRepo),
            ("themes-link", SkipReason::SymlinkInRepo),
        ]
    );
}

/// Review of #11, finding 5: names are found exactly among a folder's
/// entries, never by opening the path. On a case-insensitive disk (macOS's
/// default), opening `Kitty` or `École` would find `kitty` or `école`.
#[test]
fn a_source_is_found_by_its_exact_name_only() {
    let repo = Repo::new(&["kitty/kitty.conf", "école/notes.txt"]);
    for written in ["Kitty", "École", "kitty/../kitty"] {
        let Ok(path) = RelPath::new(written) else {
            continue; // `..` can't even be written
        };
        let listing = repo
            .source()
            .files(&PackageSpec {
                source: Some(path),
                ..PackageSpec::implicit(&name("x"))
            })
            .unwrap();
        assert!(listing.files.is_empty(), "{written}: {listing:?}");
        assert_eq!(skipped(&listing), [(written, SkipReason::NotFound)]);
    }
    let listing = repo.source().files(&with_source("école")).unwrap();
    assert_eq!(files(&listing), ["notes.txt"]);

    // The same for a `files` entry.
    let spec = PackageSpec {
        files: Some(vec![rel("KITTY.conf"), rel("kitty.conf")]),
        ..with_source("kitty")
    };
    let listing = repo.source().files(&spec).unwrap();
    assert_eq!(files(&listing), ["kitty.conf"]);
    assert_eq!(skipped(&listing), [("KITTY.conf", SkipReason::NotFound)]);
}

#[test]
fn files_entries_and_a_source_that_is_a_link() {
    let repo = Repo::new(&[".zshrc", ".zshenv", "nvim/lua/a.lua", "nvim/lua/b/c.lua"]);
    symlink("/etc", repo.path("linked")).unwrap();
    symlink("/etc/hosts", repo.path(".zprofile")).unwrap();
    let root = PackageSpec {
        source: None,
        files: Some(vec![rel(".zshrc"), rel(".zprofile"), rel(".zlogin")]),
        target: Target::home(),
        ignore: Vec::new(),
        os: Vec::new(),
    };
    let listing = repo.source().files(&root).unwrap();
    assert_eq!(files(&listing), [".zshrc"]);
    assert_eq!(
        skipped(&listing),
        // Entries are walked in order, each once.
        [
            (".zlogin", SkipReason::NotFound),
            (".zprofile", SkipReason::SymlinkInRepo),
        ]
    );

    let dir_entry = PackageSpec {
        files: Some(vec![rel("lua")]),
        ..with_source("nvim")
    };
    let listing = repo.source().files(&dir_entry).unwrap();
    assert_eq!(files(&listing), ["lua/a.lua", "lua/b/c.lua"]);

    let listing = repo.source().files(&with_source("linked")).unwrap();
    assert_eq!(skipped(&listing), [("linked", SkipReason::SymlinkInRepo)]);
    let listing = repo.source().files(&with_source("nowhere")).unwrap();
    assert_eq!(skipped(&listing), [("nowhere", SkipReason::NotFound)]);
}

/// Review of #11, round 3: the manifest's top-level `ignore` is the
/// service's business; the spec asked for is walked as it is.
#[test]
fn the_top_level_ignore_does_not_apply_to_the_spec_asked_for() {
    let repo = Repo::new(&["kitty/kitty.conf"]);
    fs::write(repo.path("homr.toml"), "ignore = [\"kitty\"]\n").unwrap();
    let source = repo.source();
    assert!(source.manifest().is_ok());
    let listing = source
        .files(&PackageSpec::implicit(&name("kitty")))
        .unwrap();
    assert_eq!(files(&listing), ["kitty.conf"]);
}

#[test]
fn entries_are_exact_and_never_listed_through_a_link() {
    let repo = Repo::new(&["kitty/kitty.conf", "README.md"]);
    symlink(repo.path("kitty"), repo.path("alias")).unwrap();
    let source = repo.source();
    let top: Vec<(String, bool)> = source
        .entries(None)
        .unwrap()
        .into_iter()
        .map(|e| (e.name, e.is_dir))
        .collect();
    assert_eq!(
        top,
        [
            ("README.md".to_owned(), false),
            ("alias".to_owned(), false),
            ("kitty".to_owned(), true),
        ]
    );
    assert!(source.entries(Some(&rel("alias"))).unwrap().is_empty());
    assert!(source.entries(Some(&rel("Kitty"))).unwrap().is_empty());
    assert_eq!(source.entries(Some(&rel("kitty"))).unwrap().len(), 1);
}

#[test]
fn a_walk_stops_at_its_depth() {
    let deep: String = (0..=MAX_DEPTH + 1).map(|i| format!("d{i}/")).collect();
    let repo = Repo::new(&[&format!("x/{deep}f"), "x/top"]);
    let listing = repo.source().files(&with_source("x")).unwrap();
    assert_eq!(files(&listing), ["top"]);
    assert!(
        listing
            .skipped
            .iter()
            .any(|s| s.reason == SkipReason::TooMany),
        "{listing:?}"
    );
}

#[test]
fn a_name_that_is_not_utf8_is_skipped() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let repo = Repo::new(&["x/ok"]);
    let bad = repo.path("x").join(OsStr::from_bytes(b"bad\xff"));
    if fs::write(&bad, "").is_err() {
        return; // the disk refuses such names (APFS): nothing to skip
    }
    let listing = repo.source().files(&with_source("x")).unwrap();
    assert_eq!(files(&listing), ["ok"]);
    assert_eq!(listing.skipped[0].reason, SkipReason::NotUtf8);
}

#[test]
fn the_manifest_is_read_with_care() {
    let repo = Repo::new(&["kitty/kitty.conf"]);
    let source = repo.source();
    assert_eq!(source.manifest().unwrap(), Manifest::default());

    fs::write(repo.path("homr.toml"), "[packages.x]\ntargte = \"~\"\n").unwrap();
    let message = source.manifest().unwrap_err().to_string();
    assert!(message.contains("unknown field"), "{message}");

    fs::write(repo.path("homr.toml"), "#".repeat(70_000)).unwrap();
    let message = source.manifest().unwrap_err().to_string();
    assert!(message.contains("64 KiB"), "{message}");

    fs::remove_file(repo.path("homr.toml")).unwrap();
    symlink("/etc/passwd", repo.path("homr.toml")).unwrap();
    let message = source.manifest().unwrap_err().to_string();
    assert!(message.contains("symbolic link"), "{message}");
    assert!(message.starts_with("homr.toml: "), "{message}");
}

// --- Review of #12 -------------------------------------------------------------

/// Finding 6: the walk is bounded by what it reads (folders and links
/// too), across every `files` entry; this also tests the cap itself.
#[test]
fn the_walk_is_bounded_by_every_entry_it_reads() {
    let repo = Repo::new(&[]);
    for i in 0..20 {
        fs::create_dir_all(repo.path(&format!("x/empty{i:02}/inner"))).unwrap();
        symlink("/nowhere", repo.path(&format!("x/link{i:02}"))).unwrap();
    }
    let listing = repo
        .source()
        .with_limit(10)
        .files(&with_source("x"))
        .unwrap();
    assert!(listing.files.is_empty());
    let count = |reason| {
        listing
            .skipped
            .iter()
            .filter(|s| s.reason == reason)
            .count()
    };
    assert_eq!(count(SkipReason::TooMany), 1, "{listing:?}");
    assert!(count(SkipReason::SymlinkInRepo) < 10, "stopped early");

    // An entry named twice is walked once: a missing one is reported once.
    let twice = PackageSpec {
        files: Some(vec![rel("gone"), rel("gone"), rel("empty00")]),
        ..with_source("x")
    };
    let listing = repo.source().files(&twice).unwrap();
    assert_eq!(
        listing.skipped,
        [Skipped {
            path: "gone".into(),
            reason: SkipReason::NotFound,
        }]
    );
}

/// Finding 3: a file left by an adoption that stopped halfway is never
/// taken for one of the package's.
#[test]
fn a_file_left_by_an_adoption_is_not_listed() {
    let repo = Repo::new(&["zsh/.zshrc", "zsh/..zshrc.homr-adopt"]);
    let listing = repo.source().files(&with_source("zsh")).unwrap();
    assert_eq!(files(&listing), [".zshrc"]);
    // Review of #12 round 2, finding 2: but it is shown, as it may be the
    // user's only copy.
    assert_eq!(
        listing.skipped,
        [Skipped {
            path: "..zshrc.homr-adopt".into(),
            reason: SkipReason::HalfAdopted,
        }]
    );
}

/// Review of #12 round 2, finding 3: looking up `files` names reads from
/// the same budget, and stops when it runs out; the limit at the top
/// folder is shown as `.`.
#[test]
fn looking_up_names_counts_against_the_limit() {
    let repo = Repo::new(&[]);
    fs::create_dir(repo.path("x")).unwrap();
    for i in 0..30 {
        fs::write(repo.path(&format!("x/f{i:02}")), "").unwrap();
    }
    let missing = PackageSpec {
        files: Some((0..10).map(|i| rel(&format!("gone{i}"))).collect()),
        ..with_source("x")
    };
    // A folder is read once per package (round 4), so the limit has to be
    // smaller than the folder: the first lookup runs out.
    let listing = repo.source().with_limit(20).files(&missing).unwrap();
    assert_eq!(
        listing.skipped,
        [Skipped {
            path: "gone0".into(),
            reason: SkipReason::TooMany,
        }],
        "said once, then no more looking"
    );
    // Without names, the limit is hit in the source itself: shown as `.`.
    let listing = repo
        .source()
        .with_limit(5)
        .files(&with_source("x"))
        .unwrap();
    assert!(
        listing
            .skipped
            .iter()
            .any(|s| s.path == "." && s.reason == SkipReason::TooMany),
        "{listing:?}"
    );
}

/// Review of #12 round 3, finding 1: a package naming its files sees the
/// leftover beside a named file too, the file there or not.
#[test]
fn a_file_left_by_an_adoption_is_shown_for_named_files() {
    let repo = Repo::new(&[".zshrc", "..zshrc.homr-adopt", "sub/..gone.homr-adopt"]);
    let spec = PackageSpec {
        // `source = "."`: the repository's top folder.
        source: None,
        files: Some(vec![rel(".zshrc"), rel("sub/.gone")]),
        ..PackageSpec::implicit(&name("x"))
    };
    let listing = repo.source().files(&spec).unwrap();
    assert_eq!(files(&listing), [".zshrc"]);
    let mut skipped: Vec<_> = listing
        .skipped
        .iter()
        .map(|s| (s.path.as_str(), s.reason))
        .collect();
    skipped.sort_by_key(|(path, _)| *path);
    assert_eq!(
        skipped,
        [
            ("..zshrc.homr-adopt", SkipReason::HalfAdopted),
            ("sub/..gone.homr-adopt", SkipReason::HalfAdopted),
            ("sub/.gone", SkipReason::NotFound),
        ]
    );
}

/// Review of #12 round 4, finding 1: only a regular file is a leftover; a
/// link on the way to one is reported once, as the link it is.
#[test]
fn a_linked_folder_is_no_leftover() {
    let repo = Repo::new(&["elsewhere/x", "elsewhere/.x.homr-adopt"]);
    fs::create_dir(repo.path("pkg")).unwrap();
    symlink(repo.path("elsewhere"), repo.path("pkg/sub")).unwrap();
    symlink("/nowhere", repo.path("pkg/..y.homr-adopt")).unwrap();
    let spec = PackageSpec {
        files: Some(vec![rel("sub/x"), rel(".y")]),
        ..with_source("pkg")
    };
    let listing = repo.source().files(&spec).unwrap();
    let mut skipped: Vec<_> = listing
        .skipped
        .iter()
        .map(|s| (s.path.as_str(), s.reason))
        .collect();
    skipped.sort_by_key(|(path, _)| *path);
    assert_eq!(
        skipped,
        [
            (".y", SkipReason::NotFound),
            ("sub/x", SkipReason::SymlinkInRepo)
        ]
    );
}

/// Review of #12 round 4 (optional): a long `files` list in an ordinary
/// folder reads that folder once, not once per name and leftover.
#[test]
fn each_folder_is_read_once_per_package() {
    let repo = Repo::new(&[]);
    fs::create_dir(repo.path("x")).unwrap();
    for i in 0..400 {
        fs::write(repo.path(&format!("x/f{i:03}")), "").unwrap();
    }
    let spec = PackageSpec {
        files: Some((0..200).map(|i| rel(&format!("f{i:03}"))).collect()),
        ..with_source("x")
    };
    // The top folder (one entry) and `x` (400): 401 reads in all.
    let listing = repo.source().with_limit(401).files(&spec).unwrap();
    assert_eq!(listing.files.len(), 200, "{:?}", listing.skipped);
    assert!(listing.skipped.is_empty(), "{:?}", listing.skipped);
    let listing = repo.source().with_limit(400).files(&spec).unwrap();
    assert!(
        listing
            .skipped
            .iter()
            .any(|s| s.reason == SkipReason::TooMany),
        "the limit is still exact"
    );
}

// --- Review of #12, round 5 ----------------------------------------------------

/// Finding 2: in the walk too, only a regular file is a leftover; a link or
/// folder so named takes its usual way. And a leftover named in `files` is
/// never taken for a package's file.
#[test]
fn only_a_regular_file_is_a_leftover_in_the_walk_too() {
    let repo = Repo::new(&["zsh/..dir.homr-adopt/inside", "zsh/..real.homr-adopt"]);
    symlink("/nowhere", repo.path("zsh/..link.homr-adopt")).unwrap();
    let listing = repo.source().files(&with_source("zsh")).unwrap();
    assert_eq!(files(&listing), ["..dir.homr-adopt/inside"]);
    let mut skipped: Vec<_> = listing
        .skipped
        .iter()
        .map(|s| (s.path.as_str(), s.reason))
        .collect();
    skipped.sort_by_key(|(path, _)| *path);
    assert_eq!(
        skipped,
        [
            ("..link.homr-adopt", SkipReason::SymlinkInRepo),
            ("..real.homr-adopt", SkipReason::HalfAdopted),
        ]
    );

    let named = PackageSpec {
        files: Some(vec![rel("..real.homr-adopt")]),
        ..with_source("zsh")
    };
    let listing = repo.source().files(&named).unwrap();
    assert!(listing.files.is_empty(), "{listing:?}");
    assert_eq!(
        listing.skipped,
        [Skipped {
            path: "..real.homr-adopt".into(),
            reason: SkipReason::HalfAdopted,
        }]
    );
}

/// Finding 4: overlapping `files` entries report one problem once.
#[test]
fn overlapping_entries_report_once() {
    let repo = Repo::new(&["nvim/lua/init.lua"]);
    symlink("/nowhere", repo.path("nvim/lua/x")).unwrap();
    let spec = PackageSpec {
        files: Some(vec![rel("lua"), rel("lua/x")]),
        ..with_source("nvim")
    };
    let listing = repo.source().files(&spec).unwrap();
    assert_eq!(files(&listing), ["lua/init.lua"]);
    assert_eq!(
        listing.skipped,
        [Skipped {
            path: "lua/x".into(),
            reason: SkipReason::SymlinkInRepo,
        }]
    );
}
