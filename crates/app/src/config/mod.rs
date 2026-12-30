//! homr's own settings: where its config and state live, and where the
//! repository is.
//!
//! The folders follow the XDG base directories on macOS too (never
//! `~/Library`): a dotfiles tool's own config belongs where dotfiles go.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use homr_packages::domain::show;
use serde::Deserialize;

/// Past this, `config.toml` is refused, not read.
const MAX_CONFIG: u64 = 64 * 1024;

/// What homr reads from its environment, read once at start.
#[derive(Debug, Clone)]
pub struct Env {
    /// `$HOME`.
    pub home: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME`.
    pub config_home: Option<PathBuf>,
    /// `$XDG_STATE_HOME`.
    pub state_home: Option<PathBuf>,
    /// The working directory, for a relative `--repo`.
    pub cwd: Option<PathBuf>,
    /// The whole environment, for git: the SSH agent, credential helpers
    /// and `~/.gitconfig` keep working. The git adapter drops the `GIT_*`
    /// variables that could point git elsewhere.
    pub vars: Vec<(OsString, OsString)>,
}

impl Env {
    pub fn from_process() -> Self {
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        Self {
            home: var("HOME"),
            config_home: var("XDG_CONFIG_HOME"),
            state_home: var("XDG_STATE_HOME"),
            cwd: std::env::current_dir().ok(),
            vars: std::env::vars_os().collect(),
        }
    }

    /// `$HOME`: set and absolute, or homr can't place anything.
    pub fn home(&self) -> anyhow::Result<&Path> {
        match self.home.as_deref() {
            Some(home) if home.is_absolute() => Ok(home),
            Some(home) => bail!("$HOME is {}, not an absolute path", show(home)),
            None => bail!("$HOME isn't set"),
        }
    }

    /// An XDG folder: the variable if it is an absolute path (the spec says
    /// a relative one is ignored), else `fallback` below `$HOME`.
    fn xdg(&self, var: Option<&Path>, fallback: &str) -> anyhow::Result<PathBuf> {
        match var {
            Some(dir) if dir.is_absolute() => Ok(dir.to_path_buf()),
            _ => Ok(self.home()?.join(fallback)),
        }
    }

    /// `config.toml`'s path.
    pub fn config_file(&self) -> anyhow::Result<PathBuf> {
        Ok(self
            .xdg(self.config_home.as_deref(), ".config")?
            .join("homr/config.toml"))
    }

    /// `state.toml`'s path.
    pub fn state_file(&self) -> anyhow::Result<PathBuf> {
        Ok(self
            .xdg(self.state_home.as_deref(), ".local/state")?
            .join("homr/state.toml"))
    }
}

/// `config.toml`. Every key is optional; an unknown one is refused, so a
/// typo isn't silently ignored.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    /// The repository: absolute, or below `~`.
    repo: Option<String>,
}

/// homr's settings, from `config.toml` (missing: the defaults).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The repository, unless `--repo` says otherwise.
    pub repo: PathBuf,
}

impl Config {
    pub fn load(env: &Env) -> anyhow::Result<Self> {
        // Before the file: a missing `$HOME` is no fault of the file's.
        let home = env.home()?;
        let path = env.config_file()?;
        let text = read_capped(&path)?;
        Self::parse(text.as_deref(), home).with_context(|| show(&path))
    }

    /// From the file's text (`None`: there is no file).
    pub fn parse(text: Option<&str>, home: &Path) -> anyhow::Result<Self> {
        let file: ConfigFile = match text {
            Some(text) => toml::from_str(text).map_err(|e: toml::de::Error| {
                let message = homr_kernel::text::plain(e.message());
                match e.span() {
                    Some(span) => {
                        let (line, column) = homr_kernel::text::position(text, span.start);
                        anyhow::anyhow!("line {line}, column {column}: {message}")
                    }
                    None => anyhow::anyhow!("{message}"),
                }
            })?,
            None => ConfigFile::default(),
        };
        let repo = match file.repo {
            Some(repo) => expand(&repo, home)?,
            None => home.join("dotfiles"),
        };
        Ok(Self { repo })
    }
}

/// `~` or `~/…` below `$HOME`, or an absolute path; nothing relative (to
/// what?).
fn expand(text: &str, home: &Path) -> anyhow::Result<PathBuf> {
    if text == "~" {
        return Ok(home.to_path_buf());
    }
    if let Some(rest) = text.strip_prefix("~/") {
        // `~//x` is still below `~`: joining an absolute `/x` would leave it.
        return Ok(home.join(rest.trim_start_matches('/')));
    }
    let path = Path::new(text);
    if !path.is_absolute() {
        bail!(
            "repo = {:?} must be an absolute path or start with ~/",
            homr_kernel::text::plain(text)
        );
    }
    Ok(path.to_path_buf())
}

/// The file's text, `None` if there is none; refused past [`MAX_CONFIG`].
fn read_capped(path: &Path) -> anyhow::Result<Option<String>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", show(path))),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading {}", show(path)))?;
    if bytes.len() as u64 > MAX_CONFIG {
        bail!("{} is larger than {} KiB", show(path), MAX_CONFIG / 1024);
    }
    let text =
        String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{} isn't UTF-8 text", show(path)))?;
    Ok(Some(text))
}

/// What [`point_at`] did about `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pointed {
    /// homr already uses this repository.
    Already,
    /// There was no `config.toml`: one was written, naming it.
    Written(PathBuf),
    /// `config.toml` names another one (or none: `~/dotfiles`), and homr
    /// doesn't rewrite a file you may have edited: the line to put there.
    Elsewhere { config: PathBuf, line: String },
    /// The path can't be written in `config.toml` (it isn't UTF-8).
    Unwritable,
}

/// Make `repo` the one homr uses: write a `config.toml` that names it,
/// if there is none and it isn't the default already.
pub fn point_at(repo: &Path, env: &Env) -> anyhow::Result<Pointed> {
    // Real paths, as `init` and `clone` leave the repository there: `..`
    // resolved (`~/work/../dots` breaks once `work` goes) and links
    // followed, `$HOME`'s included.
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let home = &real(env.home()?);
    let repo = &real(repo);
    if real(&Config::load(env)?.repo) == *repo {
        return Ok(Pointed::Already);
    }
    let Some(text) = repo.to_str() else {
        return Ok(Pointed::Unwritable);
    };
    // `~/…` below `$HOME`, as a person would write it.
    let shown = match repo.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => match rest.to_str() {
            Some(rest) => format!("~/{rest}"),
            None => return Ok(Pointed::Unwritable),
        },
        Err(_) => text.to_owned(),
    };
    let line = format!("repo = {}", toml::Value::String(shown));
    let config = env.config_file()?;
    if let Some(dir) = config.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", show(dir)))?;
    }
    // Never over a file that is there, even one made a moment ago.
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&config);
    let mut file = match file {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return Ok(Pointed::Elsewhere { config, line });
        }
        Err(e) => return Err(e).with_context(|| format!("creating {}", show(&config))),
    };
    writeln!(file, "# homr's settings\n{line}")
        .and_then(|()| file.sync_all())
        .with_context(|| format!("writing {}", show(&config)))?;
    Ok(Pointed::Written(config))
}

/// Where the repository is: `--repo` (relative to the working directory),
/// else the config's.
pub fn repo(flag: Option<&Path>, env: &Env) -> anyhow::Result<PathBuf> {
    match flag {
        Some(path) if path.is_absolute() => Ok(path.to_path_buf()),
        Some(path) => match &env.cwd {
            Some(cwd) => Ok(cwd.join(path)),
            None => bail!(
                "--repo {} is relative, and the working directory is unknown",
                show(path)
            ),
        },
        None => Ok(Config::load(env)?.repo),
    }
}

#[cfg(test)]
mod tests;
