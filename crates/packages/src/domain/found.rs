//! What the adapters report about the repository and the target folders,
//! and how a written name is found among real ones.

use std::path::PathBuf;

use homr_kernel::RelPath;

use super::Skipped;

/// One entry of a directory in the repository, named exactly as on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// A real directory: a link to one is not.
    pub is_dir: bool,
}

/// A package's files, as the adapter walked its source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub files: Vec<RelPath>,
    pub skipped: Vec<Skipped>,
}

/// The links found below a directory, by a walk that follows none of them
/// and never enters the repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    pub links: Vec<PathBuf>,
    /// `false` if the walk stopped at its limits.
    pub complete: bool,
}

/// Where a written path stands among the repository's real names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Located {
    /// Every part is there, in the same case.
    Exact,
    /// A part is there only in another case: the path with the real name for
    /// that part (and the parts before it), the rest as written.
    OtherCase(String),
    /// A part isn't there in any case.
    Missing,
}

/// Find `path` part by part, exactly. `list` gives the entries of a
/// directory of the repository (`None` for its root). Case is ignored only
/// to suggest the real name, never to accept one: on Linux, `Kitty/` and
/// `kitty/` can both exist. A name that differs otherwise (macOS's two ways
/// of writing an accent) is `Missing`, and [`crate::port::outbound::PackageSource::files`]
/// doesn't open it either.
pub fn locate<E>(
    path: &RelPath,
    mut list: impl FnMut(Option<&RelPath>) -> Result<Vec<Entry>, E>,
) -> Result<Located, E> {
    let parts: Vec<&str> = path.parts().collect();
    let mut dir: Option<RelPath> = None;
    for (i, part) in parts.iter().enumerate() {
        let entries = list(dir.as_ref())?;
        if entries.iter().any(|e| e.name == *part) {
            dir = Some(
                match &dir {
                    None => RelPath::new(part),
                    Some(d) => d.child(part),
                }
                .expect("a part of a valid path is a valid path"),
            );
            continue;
        }
        let folded = part.to_lowercase();
        let Some(real) = entries.iter().find(|e| e.name.to_lowercase() == folded) else {
            return Ok(Located::Missing);
        };
        let mut shown: Vec<&str> = dir.iter().flat_map(RelPath::parts).collect();
        shown.push(&real.name);
        shown.extend(&parts[i + 1..]);
        return Ok(Located::OtherCase(shown.join("/")));
    }
    Ok(Located::Exact)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(path: Option<&RelPath>) -> Result<Vec<Entry>, ()> {
        let names: &[&str] = match path.map(RelPath::as_str) {
            None => &["kitty", "nvim", "Notes", "école"],
            Some("nvim") => &["lua", "init.lua"],
            Some("nvim/lua") => &["plugins"],
            _ => &[],
        };
        Ok(names
            .iter()
            .map(|n| Entry {
                name: (*n).to_owned(),
                is_dir: !n.contains('.'),
            })
            .collect())
    }

    fn at(path: &str) -> Located {
        locate(&RelPath::new(path).unwrap(), tree).unwrap()
    }

    #[test]
    fn a_path_is_found_part_by_part_in_its_own_case() {
        assert_eq!(at("kitty"), Located::Exact);
        assert_eq!(at("nvim/lua/plugins"), Located::Exact);
        assert_eq!(at("Kitty"), Located::OtherCase("kitty".into()));
        assert_eq!(
            at("nvim/Lua/plugins"),
            Located::OtherCase("nvim/lua/plugins".into())
        );
        assert_eq!(at("notes"), Located::OtherCase("Notes".into()));
        // Not only ASCII letters have a case (review of #11, finding 5).
        assert_eq!(at("École"), Located::OtherCase("école".into()));
        assert_eq!(at("vim"), Located::Missing);
        assert_eq!(at("nvim/lua/themes"), Located::Missing);
    }
}
