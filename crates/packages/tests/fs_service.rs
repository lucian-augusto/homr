//! The service on the real file system adapters: a temporary home, its
//! repository and a state folder.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::Arc;

use homr_kernel::PackageName;
use homr_packages::adapter::fs::{HomeFs, RepoSource, StateFile};
use homr_packages::application::PackagesService;
use homr_packages::domain::{ConflictPolicy, LinkRequest, Os, PackagesError};
use homr_packages::port::inbound::LinkPackages;

struct Home {
    _tmp: tempfile::TempDir,
    base: PathBuf,
}

impl Home {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let kitty = base.join("home/u/dotfiles/kitty");
        fs::create_dir_all(&kitty).unwrap();
        fs::write(kitty.join("kitty.conf"), "font_size 12").unwrap();
        Self { _tmp: tmp, base }
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.base.join(rel)
    }

    fn service(&self, state: &str) -> PackagesService {
        PackagesService::new(
            Arc::new(RepoSource::new(self.at("home/u/dotfiles"))),
            Arc::new(HomeFs::new(self.at("home/u"), self.at("home/u/dotfiles"))),
            Arc::new(StateFile::new(self.at(state))),
            Os::Linux,
        )
    }
}

fn link_kitty() -> LinkRequest {
    LinkRequest {
        packages: vec![PackageName::new("kitty").unwrap()],
        policy: ConflictPolicy::Refuse,
        dry_run: false,
    }
}

#[test]
fn linking_end_to_end_links_and_records_the_selection() {
    let home = Home::new();
    let service = home.service("home/u/.local/state/homr/state.toml");
    service.link(&link_kitty()).unwrap();
    assert_eq!(
        fs::read_link(home.at("home/u/.config/kitty/kitty.conf")).unwrap(),
        home.at("home/u/dotfiles/kitty/kitty.conf")
    );
    let state = fs::read_to_string(home.at("home/u/.local/state/homr/state.toml")).unwrap();
    assert!(state.contains("kitty"), "{state}");
}

/// Review of #12, finding 1: a state folder homr refuses (here a link)
/// stops the command before `$HOME` changes, not after.
#[test]
fn a_state_folder_homr_refuses_stops_the_command_before_any_change() {
    let home = Home::new();
    fs::create_dir_all(home.at("elsewhere")).unwrap();
    fs::create_dir_all(home.at("home/u/.local/state")).unwrap();
    symlink(home.at("elsewhere"), home.at("home/u/.local/state/homr")).unwrap();
    let service = home.service("home/u/.local/state/homr/state.toml");
    let err = service.link(&link_kitty()).unwrap_err();
    assert!(matches!(err, PackagesError::State(_)), "{err:?}");
    assert!(
        fs::symlink_metadata(home.at("home/u/.config/kitty/kitty.conf")).is_err(),
        "$HOME is unchanged"
    );
}
