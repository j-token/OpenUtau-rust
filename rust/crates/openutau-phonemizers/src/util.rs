//! .NET string semantics the C# phonemizers rely on.

use unicode_normalization::UnicodeNormalization;

/// `string.ToLowerInvariant`: per-character mapping, without Rust's context-dependent final sigma rule.
pub fn to_lower_invariant(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// `string.ToUpperInvariant`.
pub fn to_upper_invariant(s: &str) -> String {
    s.chars().flat_map(char::to_uppercase).collect()
}

/// `string.Split()` without arguments: splits on every whitespace character and keeps empty entries.
pub fn split_whitespace_keep_empty(s: &str) -> Vec<&str> {
    s.split(char::is_whitespace).collect()
}

/// `string.Normalize()` (NFC).
pub fn nfc(s: &str) -> String {
    s.nfc().collect()
}

/// Lines as `StreamReader.ReadLine` yields them: a leading BOM is dropped, `\r\n`, `\n` and `\r` end lines,
/// and a trailing line break does not produce an empty last line.
pub fn read_lines(text: &str) -> Vec<&str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match rest.find(['\r', '\n']) {
            Some(i) => {
                lines.push(&rest[..i]);
                let skip = if rest[i..].starts_with("\r\n") { 2 } else { 1 };
                rest = &rest[i + skip..];
            }
            None => {
                lines.push(rest);
                break;
            }
        }
    }
    lines
}

/// The last UTF-16 code unit of a string as .NET `string.LastOrDefault().ToString()` gives it,
/// approximated by the last scalar value; `"\0"` for an empty string.
pub fn last_char_string(s: &str) -> String {
    s.chars().last().map(String::from).unwrap_or_else(|| "\0".to_string())
}

/// `string.FirstOrDefault().ToString()`.
pub fn first_char_string(s: &str) -> String {
    s.chars().next().map(String::from).unwrap_or_else(|| "\0".to_string())
}

/// Length in UTF-16 code units, as .NET `string.Length`.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// `string.Substring(start, length)` counted in characters; callers only pass BMP text.
pub fn substring(s: &str, start: usize, length: usize) -> String {
    s.chars().skip(start).take(length).collect()
}

/// `string.Substring(start)` counted in characters.
pub fn substring_from(s: &str, start: usize) -> String {
    s.chars().skip(start).collect()
}

/// Rounds like `Convert.ToInt32(double)` and `Math.Round`: ties to even.
pub fn round_to_i32(value: f64) -> i32 {
    value.round_ties_even() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_lines_drops_trailing_break_and_bom() {
        assert_eq!(read_lines("\u{feff}a\r\nb\nc\r"), vec!["a", "b", "c"]);
        assert_eq!(read_lines("a\n\nb"), vec!["a", "", "b"]);
        assert!(read_lines("").is_empty());
    }

    #[test]
    fn split_keeps_empty_entries() {
        assert_eq!(split_whitespace_keep_empty("a  b"), vec!["a", "", "b"]);
    }
}
