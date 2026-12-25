//! The one rule for printing text homr didn't write: file and package names
//! from a repository, the manifest's words, and whatever `git` or a remote
//! prints. It lives in the kernel because every crate that touches such text
//! must apply the same filter.

/// Make untrusted text (file names, git and remote messages) safe to print. Drops:
/// - control characters (escape sequences, CR/LF);
/// - every Unicode format character (category Cf): bidi controls that
///   reorder text, zero-width characters, and tag characters that can
///   smuggle invisible instructions;
/// - other invisible characters used the same way: variation selectors,
///   line/paragraph separators, the combining grapheme joiner, Hangul fillers.
///
/// ZWJ (U+200D) goes too: emoji sequences fall apart into their parts, which
/// is a fair price for showing exactly what is there.
pub fn plain(text: &str) -> String {
    visible(text).collect()
}

/// Where byte `offset` of `source` is, as people count: line and column,
/// both from 1, the column in characters. For a parser's error, which
/// gives a byte offset and would otherwise quote the input over several
/// lines. An offset past the end, or inside a character, is taken as the
/// nearest place before it.
pub fn position(source: &str, offset: usize) -> (usize, usize) {
    let mut end = offset.min(source.len());
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    let before = &source[..end];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, column)
}

/// The characters of `text` that [`plain`] keeps, without allocating: for
/// comparing untrusted text as it is printed.
pub fn visible(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|&c| !is_hidden(c))
}

/// Whether [`plain`] drops `c`.
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            // Format characters (Unicode 16 category Cf).
            '\u{00AD}'
                | '\u{0600}'..='\u{0605}'
                | '\u{061C}'
                | '\u{06DD}'
                | '\u{070F}'
                | '\u{0890}'..='\u{0891}'
                | '\u{08E2}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{110BD}'
                | '\u{110CD}'
                | '\u{13430}'..='\u{1343F}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0001}'
                | '\u{E0020}'..='\u{E007F}'
                // Invisible, but not Cf.
                | '\u{034F}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180D}'
                | '\u{180F}'
                | '\u{2028}'..='\u{2029}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FFA0}'
                | '\u{E0100}'..='\u{E01EF}'
        )
}

#[cfg(test)]
mod tests {

    #[test]
    fn positions_count_lines_and_characters_from_one() {
        let source = "a = 1\nbé = [\"x\"]\n";
        assert_eq!(position(source, 0), (1, 1));
        assert_eq!(position(source, 4), (1, 5));
        // After `bé = ` on line 2: 5 characters, 6 bytes.
        assert_eq!(position(source, 6 + 6), (2, 6));
        // Inside `é`, or past the end: the nearest place before.
        assert_eq!(position(source, 6 + 2), (2, 2));
        assert_eq!(position(source, 999), (3, 1));
    }

    use super::*;

    #[test]
    fn plain_strips_escapes_and_bidi_controls() {
        assert_eq!(
            plain("a\x1b[31mb\u{202e}c\r\nd\u{2067}e\u{9b}f\u{200f}g"),
            "a[31mbcdefg"
        );
        assert_eq!(plain("Fix: café ✓ 日本 ü"), "Fix: café ✓ 日本 ü");
    }

    #[test]
    fn plain_strips_invisible_characters() {
        // "ignore" spelled in tag characters, as used to hide instructions.
        let tags: String = "ignore"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        let hidden = format!(
            "a\u{200B}b\u{200C}c\u{200D}d\u{2060}e\u{2064}f\u{FEFF}g\u{00AD}h\u{206A}i\u{206F}j\u{FFF9}k\u{FFFB}l\u{E0001}{tags}\u{E007F}m\u{FE0F}n\u{E0100}o\u{2028}p\u{3164}q"
        );
        assert_eq!(plain(&hidden), "abcdefghijklmnopq");
    }

    #[test]
    fn visible_matches_plain() {
        let text = "\u{200B}Zed\u{E0041}\u{202E}";
        assert_eq!(visible(text).collect::<String>(), plain(text));
        assert_eq!(plain(text), "Zed");
    }
}
