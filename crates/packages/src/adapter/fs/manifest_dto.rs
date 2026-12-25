//! `homr.toml` as written, and its mapping into the domain's [`Manifest`].
//! Every value goes through its checked constructor; unknown keys are
//! refused, so a misspelt `targte` isn't silently ignored.

use std::collections::{BTreeMap, BTreeSet};

use homr_kernel::{PackageName, ProfileName, RelPath, text};
use serde::Deserialize;

use crate::domain::{Glob, Manifest, ManifestError, Os, PackageSpec, Target};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestDto {
    #[serde(default)]
    ignore: Vec<String>,
    #[serde(default)]
    packages: BTreeMap<String, PackageDto>,
    #[serde(default)]
    profiles: BTreeMap<String, ProfileDto>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageDto {
    source: Option<String>,
    files: Option<Vec<String>>,
    target: Option<String>,
    #[serde(default)]
    ignore: Vec<String>,
    #[serde(default)]
    os: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileDto {
    packages: Vec<String>,
}

fn err(message: String) -> ManifestError {
    ManifestError(message)
}

fn glob(pattern: &str, whose: &str) -> Result<Glob, ManifestError> {
    Glob::new(pattern).ok_or_else(|| {
        err(format!(
            "{whose}: ignore pattern {:?} must be a non-empty name, without `/`",
            text::plain(pattern)
        ))
    })
}

fn rel(path: &str, whose: &str) -> Result<RelPath, ManifestError> {
    RelPath::new(path).map_err(|e| err(format!("{whose}: {e}")))
}

/// toml's error on one line: where, then what. Its own display quotes the
/// input over several lines; the message alone may still quote a value, so
/// it is filtered.
fn toml_error(source: &str, e: &toml::de::Error) -> String {
    let message = text::plain(e.message());
    match e.span() {
        Some(span) => {
            let (line, column) = text::position(source, span.start);
            format!("line {line}, column {column}: {message}")
        }
        None => message,
    }
}

/// Parse `homr.toml`'s text into the domain's manifest.
pub(super) fn parse(text_in: &str) -> Result<Manifest, ManifestError> {
    let dto: ManifestDto = toml::from_str(text_in).map_err(|e| err(toml_error(text_in, &e)))?;
    let ignore = dto
        .ignore
        .iter()
        .map(|g| glob(g, "ignore"))
        .collect::<Result<_, _>>()?;
    let mut declared = BTreeMap::new();
    for (name, p) in dto.packages {
        let name = PackageName::new(&name).map_err(|e| err(e.to_string()))?;
        let whose = format!("package {name}");
        let source = match p.source.as_deref() {
            None => Some(RelPath::new(name.as_str()).map_err(|e| err(e.to_string()))?),
            Some(".") => None,
            Some(s) => Some(rel(s.trim_end_matches('/'), &whose)?),
        };
        let files = p
            .files
            .map(|files| {
                files
                    .iter()
                    .map(|f| rel(f.trim_end_matches('/'), &whose))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        let target = match p.target.as_deref() {
            None => Target::config_dir(&name),
            Some(t) => Target::parse(t).map_err(|e| err(format!("{whose}: {e}")))?,
        };
        let ignore = p
            .ignore
            .iter()
            .map(|g| glob(g, &whose))
            .collect::<Result<_, _>>()?;
        let os =
            p.os.iter()
                .map(|o| {
                    Os::parse(o).ok_or_else(|| {
                        err(format!(
                            "{whose}: os {:?} must be \"macos\" or \"linux\"",
                            text::plain(o)
                        ))
                    })
                })
                .collect::<Result<_, _>>()?;
        declared.insert(
            name,
            PackageSpec {
                source,
                files,
                target,
                ignore,
                os,
            },
        );
    }
    let mut profiles = BTreeMap::new();
    for (name, p) in dto.profiles {
        let name = ProfileName::new(&name).map_err(|e| err(e.to_string()))?;
        let packages: BTreeSet<PackageName> = p
            .packages
            .iter()
            .map(|n| PackageName::new(n).map_err(|e| err(format!("profile {name}: {e}"))))
            .collect::<Result<_, _>>()?;
        profiles.insert(name, packages);
    }
    Manifest::new(ignore, declared, profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_architecture_example_reads() {
        let m = parse(
            r#"
ignore = ["scripts", "agents"]

[packages.zsh]
source = "."
files  = [".zshrc"]
target = "~"

[packages.doom]
source = ".config/doom"

[packages.kitty]
ignore = ["*.bak"]

[packages.hypr]
os = ["linux"]

[profiles.mac]
packages = ["zsh", "doom", "kitty"]
"#,
        )
        .unwrap();
        let d = m.declared();
        let zsh = &d[&PackageName::new("zsh").unwrap()];
        assert_eq!(zsh.source, None);
        assert_eq!(zsh.target, Target::home());
        let doom = &d[&PackageName::new("doom").unwrap()];
        assert_eq!(doom.source.as_ref().unwrap().as_str(), ".config/doom");
        assert_eq!(doom.target.display(), "~/.config/doom");
        let kitty = &d[&PackageName::new("kitty").unwrap()];
        assert_eq!(kitty.source.as_ref().unwrap().as_str(), "kitty");
        assert!(kitty.ignores("old.bak"));
        assert_eq!(d[&PackageName::new("hypr").unwrap()].os, [Os::Linux]);
        assert_eq!(m.profiles().len(), 1);
    }

    /// A hostile or careless manifest: each is refused, with a message that
    /// carries no control characters.
    #[test]
    fn a_hostile_manifest_is_refused() {
        let cases = [
            ("[packages.x]\ntargte = \"~\"", "unknown field"),
            (
                "[packages.x]\ntarget = \"/etc\"",
                "only links inside your home",
            ),
            ("[packages.x]\ntarget = \"~/../etc\"", "target"),
            ("[packages.x]\nsource = \"../outside\"", "package x"),
            ("[packages.x]\nsource = \"/etc\"", "package x"),
            ("[packages.x]\nfiles = [\".git/config\"]", "never links"),
            ("[packages.\"a/b\"]\n", "not valid"),
            ("[packages.x]\nos = [\"windows\"]", "macos"),
            ("ignore = [\"a/b\"]", "without `/`"),
            ("[profiles.p]\npackages = [\"../x\"]", "profile p"),
            ("x = \"\\u001b]0;pwned\\u0007\"", "unknown field"),
        ];
        for (manifest, expected) in cases {
            let message = parse(manifest).unwrap_err().to_string();
            assert!(
                message.contains(expected),
                "{manifest:?}: {message:?} lacks {expected:?}"
            );
            // One line, nothing hidden.
            assert!(
                !message.chars().any(char::is_control),
                "{manifest:?}: {message:?}"
            );
        }
        // toml's errors say where, instead of quoting the input.
        let message = parse("[packages.x]\ntargte = \"~\"")
            .unwrap_err()
            .to_string();
        assert!(
            message.starts_with("line 2, column 1: unknown field"),
            "{message}"
        );
        // An escape character is a valid name (the kernel refuses only what
        // could leave the folder): kept as written, shown filtered.
        let m = parse("[packages.x]\nsource = \"\\u001b[31mred\"").unwrap();
        let source = m.declared()[&PackageName::new("x").unwrap()]
            .source
            .clone()
            .unwrap();
        assert_eq!(source.as_str(), "\u{1b}[31mred");
        assert_eq!(source.display(), "[31mred");
    }
}
