//! How homr prints: every line through `text::plain`, paths below `$HOME`
//! as `~/…`.

use std::path::Path;

use homr_kernel::text;
use homr_packages::domain::show;

/// Text with line breaks kept, and every line filtered: for messages
/// homr didn't write all of (errors that quote a path, clap's that quote
/// the command line).
pub fn lines(text: &str) -> String {
    let mut out: Vec<String> = text.lines().map(text::plain).collect();
    if text.ends_with('\n') {
        out.push(String::new());
    }
    out.join("\n")
}

/// Text on one line, filtered: line breaks become spaces, then everything
/// [`text::plain`] drops goes. For a message promised to be one line.
pub fn one_line(text: &str) -> String {
    text.lines().map(text::plain).collect::<Vec<_>>().join(" ")
}

/// `path` for the terminal: `~/…` below `home`, filtered.
pub fn path(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", show(rest)),
        Err(_) => show(path),
    }
}

/// `n thing` or `n things`.
pub fn count(n: usize, thing: &str) -> String {
    if n == 1 {
        format!("1 {thing}")
    } else {
        format!("{n} {thing}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_is_filtered_and_kept_apart() {
        assert_eq!(lines("a\x1b[2J\nb\u{202e}c\n"), "a[2J\nbc\n");
        assert_eq!(lines("one"), "one");
    }

    #[test]
    fn one_line_is_one_line() {
        assert_eq!(one_line("a\x1b[2J\nb\u{202e}c\n"), "a[2J bc");
    }

    #[test]
    fn paths_below_home_are_shown_from_the_tilde() {
        let home = Path::new("/home/u");
        assert_eq!(path(Path::new("/home/u"), home), "~");
        assert_eq!(path(Path::new("/home/u/.zshrc"), home), "~/.zshrc");
        assert_eq!(path(Path::new("/home/uv/x"), home), "/home/uv/x");
        assert_eq!(path(Path::new("/home/u/a\x1bb"), home), "~/ab");
    }

    #[test]
    fn counts() {
        assert_eq!(count(1, "file"), "1 file");
        assert_eq!(count(0, "file"), "0 files");
        assert_eq!(count(3, "link"), "3 links");
    }
}
