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
        [
            (".zprofile", SkipReason::SymlinkInRepo),
            (".zlogin", SkipReason::NotFound),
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
