//! [`SelectionStore`] in a TOML file outside the repository.

use std::fs::{self, DirBuilder, File};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use homr_kernel::{PackageName, ProfileName, text};
use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

use super::read_capped;
use crate::domain::{PackagesError, Selection, show};
use crate::port::outbound::SelectionStore;

/// This machine's selection, in `state.toml` (usually
/// `$XDG_STATE_HOME/homr/state.toml`). Its folder is made private (0700),
/// the file 0600; it is replaced whole, never written in place, and
/// changed under a lock (`state.lock`, next to it).
#[derive(Debug, Clone)]
pub struct StateFile {
    path: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StateDto {
    #[serde(default)]
    active: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
}

fn state_error(message: String) -> PackagesError {
    PackagesError::State(message)
}

impl StateFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn dir(&self) -> Result<&Path, PackagesError> {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| state_error(format!("{} has no folder", show(&self.path))))
    }

    /// The folder, if it is there: refused if it is a link or no folder.
    fn checked_dir(&self) -> Result<&Path, PackagesError> {
        let dir = self.dir()?;
        match fs::symlink_metadata(dir) {
            Ok(meta) if meta.is_dir() => Ok(dir),
            Ok(_) => Err(state_error(format!(
                "{} isn't a folder (a link isn't followed)",
                show(dir)
            ))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(dir),
            Err(e) => Err(PackagesError::io("reading", dir, e)),
        }
    }

    /// The folder, made if missing (0700), and refused if it is a link.
    fn private_dir(&self) -> Result<&Path, PackagesError> {
        let dir = self.checked_dir()?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| PackagesError::io("creating", dir, e))?;
        self.checked_dir()
    }

    /// The lock file, opened (made if missing, 0600).
    fn lock_file(&self) -> Result<File, PackagesError> {
        let lock_path = self.private_dir()?.join("state.lock");
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&lock_path)
            .map_err(|e| PackagesError::io("opening", &lock_path, e))
    }

    fn write(&self, selection: &Selection) -> Result<(), PackagesError> {
        let dto = StateDto {
            active: selection
                .active
                .iter()
                .map(|n| n.as_str().to_owned())
                .collect(),
            profile: selection.profile.as_ref().map(|p| p.as_str().to_owned()),
        };
        let body = toml::to_string(&dto).map_err(|e| state_error(e.to_string()))?;
        let dir = self.dir()?;
        let temp = dir.join(".state.toml.new");
        // Left by a crash: the lock is held, so no one else is writing it.
        let _ = fs::remove_file(&temp);
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|e| PackagesError::io("writing", &temp, e))?;
        file.write_all(body.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| PackagesError::io("writing", &temp, e))?;
        fs::rename(&temp, &self.path).map_err(|e| PackagesError::io("saving", &self.path, e))
    }
}

impl SelectionStore for StateFile {
    fn load(&self) -> Result<Selection, PackagesError> {
        self.checked_dir()?;
        let Some(body) = read_capped(&self.path, state_error)? else {
            return Ok(Selection::default());
        };
        let dto: StateDto = toml::from_str(&body).map_err(|e| {
            state_error(format!(
                "{}: {}",
                show(&self.path),
                text::plain(&e.to_string())
            ))
        })?;
        let bad = |e: homr_kernel::KernelError| state_error(format!("{}: {e}", show(&self.path)));
        Ok(Selection {
            active: dto
                .active
                .iter()
                .map(|n| PackageName::new(n).map_err(bad))
                .collect::<Result<_, _>>()?,
            profile: dto
                .profile
                .as_deref()
                .map(|p| ProfileName::new(p).map_err(bad))
                .transpose()?,
        })
    }

    fn prepare(&self) -> Result<(), PackagesError> {
        self.lock_file().map(drop)
    }

    fn update(&self, change: &mut dyn FnMut(&mut Selection)) -> Result<Selection, PackagesError> {
        let lock = self.lock_file()?;
        // Held until `lock` is dropped, at the end of this call.
        flock(&lock, FlockOperation::LockExclusive)
            .map_err(|e| PackagesError::io("locking", &self.path, e.into()))?;
        let mut selection = self.load()?;
        change(&mut selection);
        self.write(&selection)?;
        Ok(selection)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    use super::*;

    fn name(s: &str) -> PackageName {
        PackageName::new(s).unwrap()
    }

    #[test]
    fn a_selection_is_saved_privately_and_read_back() {
        let tmp = tempfile::tempdir().unwrap();
        let store = StateFile::new(tmp.path().join("state/homr/state.toml"));
        assert_eq!(store.load().unwrap(), Selection::default());
        let saved = store
            .update(&mut |s| {
                s.active.insert(name("kitty"));
                s.profile = Some(ProfileName::new("desk").unwrap());
            })
            .unwrap();
        assert_eq!(store.load().unwrap(), saved);
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&tmp.path().join("state/homr")), 0o700);
        assert_eq!(mode(&tmp.path().join("state/homr/state.toml")), 0o600);
    }

    #[test]
    fn concurrent_updates_are_not_lost() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("homr/state.toml");
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let store = Arc::new(StateFile::new(path.clone()));
                std::thread::spawn(move || {
                    store
                        .update(&mut |s| {
                            s.active.insert(name(&format!("p{i}")));
                        })
                        .unwrap();
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(StateFile::new(path).load().unwrap().active.len(), 8);
    }

    #[test]
    fn a_bad_state_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.toml");
        for (body, expected) in [
            ("active = [\"../x\"]", "not valid"),
            ("actives = []", "unknown field"),
        ] {
            fs::write(&path, body).unwrap();
            let message = StateFile::new(&path).load().unwrap_err().to_string();
            assert!(message.contains(expected), "{message}");
        }
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", &path).unwrap();
        let message = StateFile::new(&path).load().unwrap_err().to_string();
        assert!(message.contains("symbolic link"), "{message}");

        // Review of #12, finding 1: a linked folder is refused by every
        // call, `load` and `prepare` included, not only by `update`.
        let elsewhere = tmp.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, tmp.path().join("linked")).unwrap();
        let store = StateFile::new(tmp.path().join("linked/state.toml"));
        assert!(store.load().is_err());
        assert!(store.prepare().is_err());
        assert!(store.update(&mut |_| {}).is_err());
        assert!(!elsewhere.join("state.lock").exists());
    }
}
