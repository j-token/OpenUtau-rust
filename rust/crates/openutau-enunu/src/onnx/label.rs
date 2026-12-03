//! nnmnkwii.io.hts: HTS label files and question sets
//! (<https://github.com/r9y9/nnmnkwii/blob/master/nnmnkwii/io/hts.py>).
//!
//! The regexes are built from .NET-escaped patterns, as the C# port builds them. .NET
//! `Regex.Escape` leaves `]`, `}` and `-` alone, so the number patterns written with `\]` or `\-`
//! never match and stay literal; they are kept that way.

use anyhow::{bail, ensure};
use once_cell::sync::Lazy;
use regex::Regex;

static SPACES: Lazy<Regex> = Lazy::new(|| Regex::new(" +").unwrap());

pub struct HtsLabel {
    pub start_time: i32,
    pub end_time: i32,
    pub context: String,
}

/// `hts.load(lines)`: `start end context` or a bare context per line; lines starting with # are skipped.
pub fn load_labels<S: AsRef<str>>(lines: &[S]) -> anyhow::Result<Vec<HtsLabel>> {
    let mut labels = Vec::with_capacity(lines.len());
    for line in lines {
        let line = line.as_ref();
        let first = line.chars().next().ok_or_else(|| anyhow::anyhow!("Index was outside the bounds of the array."))?;
        if first == '#' {
            continue;
        }
        let cols: Vec<&str> = SPACES.split(line.trim()).collect();
        let label = match cols.as_slice() {
            [start, end, context] => HtsLabel { start_time: start.trim().parse()?, end_time: end.trim().parse()?, context: context.to_string() },
            [context] => HtsLabel { start_time: -1, end_time: -1, context: context.to_string() },
            _ => bail!("Not supported for now"),
        };
        labels.push(label);
    }
    Ok(labels)
}

/// Whether the first label ends with a state number like `[2]`.
pub fn is_state_alignment_label(labels: &[HtsLabel]) -> anyhow::Result<bool> {
    let context: Vec<char> = labels.first().map(|l| l.context.chars().collect()).unwrap_or_default();
    ensure!(context.len() >= 3, "Index was outside the bounds of the array.");
    Ok(context[context.len() - 1] == ']' && context[context.len() - 3] == '[')
}

/// .NET `Regex.Escape`.
fn dotnet_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        match c {
            '\\' | '*' | '+' | '?' | '|' | '{' | '[' | '(' | ')' | '^' | '$' | '.' | '#' | ' ' => {
                escaped.push('\\');
                escaped.push(c);
            }
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\x0c' => escaped.push_str("\\f"),
            _ => escaped.push(c),
        }
    }
    escaped
}

/// Converts an HTK-style question into a regex. With `convert_number_pattern`, `(\d+)`,
/// `([\d\.]+)` and `([-\d]+)` stay unescaped to extract continuous values.
pub fn wildcards_to_regex(question: &str, convert_number_pattern: bool, convert_svs_pattern: bool) -> String {
    let mut prefix = "";
    let mut postfix = "";
    if question.contains('*') {
        if !question.starts_with('*') {
            prefix = "\\A";
        }
        if !question.ends_with('*') {
            // nnmnkwii writes \Z here; the C# port writes \A, so such questions never match.
            postfix = "\\A";
        }
    }
    let mut pattern = format!("{prefix}{}{postfix}", dotnet_escape(question.trim_matches('*')).replace("\\*", ".*"));
    if convert_number_pattern {
        pattern = pattern
            .replace(r"\(\\d\+\)", r"(\d+)")
            .replace(r"\(\[\-\\d\]\+\)", r"([-\d]+)")
            .replace(r"\(\[\\d\\\.\]\+\)", r"([\d\.]+)");
    }
    // Singing voice synthesis specific handling.
    if convert_svs_pattern {
        pattern = pattern
            .replace(r"\(\[A\-Z\]\[b\]\?\[0\-9\]\+\)", "([A-Z][b]?[0-9]+)")
            .replace(r"\(\\NOTE\)", "([A-Z][b]?[0-9]+)")
            .replace(r"\(\[pm]\\d\+\)", r"([pm]\d+)");
    }
    pattern
}

pub type BinaryQuestions = Vec<(String, Vec<Regex>)>;
pub type NumericQuestions = Vec<(String, Regex)>;

/// `hts.load_question_set`: `QS` lines become binary features, `CQS` lines numeric ones.
/// `append_hat_for_ll` anchors LL questions, whose left context is the phoneme before the previous one.
pub fn load_question_set<S: AsRef<str>>(lines: &[S], append_hat_for_ll: bool, convert_svs_pattern: bool) -> anyhow::Result<(BinaryQuestions, NumericQuestions)> {
    let mut binary = Vec::new();
    let mut numeric = Vec::new();
    let out_of_range = || anyhow::anyhow!("Index was outside the bounds of the array.");
    for line in lines {
        let line = line.as_ref().replace('\n', "");
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let name = SPACES.split(&line).nth(1).ok_or_else(out_of_range)?.replace(['"', '\''], "");
        let braced = line.split('{').nth(1).ok_or_else(out_of_range)?;
        let questions: Vec<&str> = braced.split('}').next().unwrap_or("").trim().split(',').collect();
        let fields: Vec<&str> = line.split(' ').collect();
        let question_key = fields.get(1).ok_or_else(out_of_range)?;
        match fields[0] {
            "CQS" => {
                ensure!(questions.len() == 1, "AssertionError");
                let pattern = wildcards_to_regex(questions[0], true, convert_svs_pattern);
                numeric.push((name, Regex::new(&pattern)?));
            }
            "QS" => {
                let mut regexes = Vec::with_capacity(questions.len());
                for question in questions {
                    let mut pattern = wildcards_to_regex(question, false, convert_svs_pattern);
                    if append_hat_for_ll && question_key.contains("LL-") {
                        let first = pattern.chars().next().ok_or_else(out_of_range)?;
                        if first != '^' {
                            pattern.insert(0, '^');
                        }
                    }
                    regexes.push(Regex::new(&pattern)?);
                }
                binary.push((name, regexes));
            }
            _ => bail!("Not supported question format"),
        }
    }
    Ok((binary, numeric))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_have_times_or_only_a_context() {
        let labels = load_labels(&["# comment", "0  500 a-b+c", "x"]).unwrap();

        assert_eq!(labels.len(), 2);
        assert_eq!((labels[0].start_time, labels[0].end_time, labels[0].context.as_str()), (0, 500, "a-b+c"));
        assert_eq!((labels[1].start_time, labels[1].context.as_str()), (-1, "x"));
        assert!(load_labels(&["1 2 3 4"]).is_err());
        assert!(load_labels(&[""]).is_err());
    }

    #[test]
    fn state_alignment_is_read_from_the_first_label() {
        assert!(is_state_alignment_label(&load_labels(&["a-b+c[2]"]).unwrap()).unwrap());
        assert!(!is_state_alignment_label(&load_labels(&["a-b+c/J:xx~xx@1"]).unwrap()).unwrap());
    }

    #[test]
    fn wildcards_become_dot_stars_and_unstarred_ends_anchor() {
        assert_eq!(wildcards_to_regex("*-a+*", false, true), r"-a\+");
        assert_eq!(wildcards_to_regex("a^*", false, true), r"\Aa\^");
        assert_eq!(wildcards_to_regex("*_x*y", false, true), r"_x.*y\A");
        assert_eq!(wildcards_to_regex("no-wildcard", false, true), "no-wildcard");
    }

    #[test]
    fn number_and_note_patterns_follow_the_dotnet_escaping() {
        assert_eq!(wildcards_to_regex(r"*/E:(\NOTE)]*", true, true), "/E:([A-Z][b]?[0-9]+)]");
        assert_eq!(wildcards_to_regex(r"*_(\d+)+*", true, true), r"_(\d+)\+");
        assert_eq!(wildcards_to_regex(r"*~([pm]\d+)+*", true, true), r"~([pm]\d+)\+");
        assert_eq!(wildcards_to_regex(r"*@([-\d]+)#*", true, true), r"@\(\[-\\d]\+\)\#");
    }

    #[test]
    fn question_set_splits_binary_and_numeric_questions() {
        let lines = [
            "QS \"C-Phone_a\" {*-a+*,*-i+*}",
            "QS \"LL-Phone_a\" {a^*}",
            "QS \"LL-Phone_x\" {*x^*}",
            "",
            "# comment",
            r#"CQS "e1" {/E:(\NOTE)]}"#,
        ];

        let (binary, numeric) = load_question_set(&lines, true, true).unwrap();

        assert_eq!(binary.iter().map(|(n, r)| (n.as_str(), r.len())).collect::<Vec<_>>(), vec![("C-Phone_a", 2), ("LL-Phone_a", 1), ("LL-Phone_x", 1)]);
        assert_eq!(binary[1].1[0].as_str(), r"^\Aa\^");
        assert_eq!(binary[2].1[0].as_str(), r"^x\^");
        assert_eq!(numeric[0].0, "e1");
        assert!(numeric[0].1.is_match("/E:C4]"));
    }

    #[test]
    fn unknown_question_kinds_and_multi_question_cqs_fail() {
        assert!(load_question_set(&["XQS \"a\" {*}"], true, true).is_err());
        assert!(load_question_set(&["CQS \"a\" {*a*,*b*}"], true, true).is_err());
    }

    #[test]
    fn escaped_spaces_compile() {
        assert!(Regex::new(&wildcards_to_regex(" *-i+*", false, true)).unwrap().is_match(" x-i+"));
    }
}
