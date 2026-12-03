//! nnmnkwii.frontend.merlin: linguistic features from HTS labels and a question set
//! (<https://github.com/r9y9/nnmnkwii/blob/master/nnmnkwii/frontend/merlin.py>). Only phone
//! alignment without frame features is supported, as in the C# port.

use anyhow::bail;

use super::hts::name_to_tone;
use super::label::{is_state_alignment_label, BinaryQuestions, HtsLabel, NumericQuestions};

pub fn pattern_matching_binary(binary: &BinaryQuestions, label: &str) -> Vec<f32> {
    binary.iter().map(|(_, regexes)| if regexes.iter().any(|r| r.is_match(label)) { 1.0 } else { 0.0 }).collect()
}

/// A note name, a `p`/`m` signed integer or a number captured by each question; -50 for an
/// unmatched signed question and -1 for others.
pub fn pattern_matching_continuous_position(numeric: &NumericQuestions, label: &str) -> anyhow::Result<Vec<f32>> {
    let mut values = Vec::with_capacity(numeric.len());
    for (_, regex) in numeric {
        let mut value = if regex.as_str().contains(r"([-\d]+)") { -50.0 } else { -1.0 };
        if let Some(captures) = regex.captures(label) {
            let note = captures.get(1).map_or("", |m| m.as_str());
            if name_to_tone(note) > 0 {
                value = name_to_tone(note) as f32;
            } else if let Some(number) = note.strip_prefix('p') {
                value = number.trim().parse::<i32>()? as f32;
            } else if let Some(number) = note.strip_prefix('m') {
                value = -number.trim().parse::<i32>()? as f32;
            } else if let Ok(number) = note.trim().parse::<f32>() {
                value = number;
            }
        }
        values.push(value);
    }
    Ok(values)
}

/// One row of binary then numeric features per label.
pub fn linguistic_features(labels: &[HtsLabel], binary: &BinaryQuestions, numeric: &NumericQuestions) -> anyhow::Result<Vec<Vec<f32>>> {
    if is_state_alignment_label(labels)? {
        bail!("The method or operation is not implemented.");
    }
    let mut features = Vec::with_capacity(labels.len());
    for label in labels {
        let mut row = pattern_matching_binary(binary, &label.context);
        row.extend(pattern_matching_continuous_position(numeric, &label.context)?);
        features.push(row);
    }
    if features.is_empty() {
        bail!("Combination of subphone_features and add_frame_features is not supported: , False");
    }
    Ok(features)
}

#[cfg(test)]
mod tests {
    use regex::Regex;

    use super::*;
    use crate::onnx::label::load_labels;

    fn numeric(patterns: &[&str]) -> NumericQuestions {
        patterns.iter().map(|p| (p.to_string(), Regex::new(p).unwrap())).collect()
    }

    #[test]
    fn binary_features_are_one_when_any_regex_matches() {
        let binary = vec![("a".to_string(), vec![Regex::new("-a\\+").unwrap(), Regex::new("-i\\+").unwrap()]), ("k".to_string(), vec![Regex::new("-k\\+").unwrap()])];

        assert_eq!(pattern_matching_binary(&binary, "x-i+y"), vec![1.0, 0.0]);
    }

    #[test]
    fn continuous_features_read_notes_signed_ints_and_numbers() {
        let questions = numeric(&["/E:([A-Z][b]?[0-9]+)]", r"~([pm]\d+)\+", r"_(\d+)\+", r"@([-\d]+)#", "/Z:(x)"]);

        let values = pattern_matching_continuous_position(&questions, "/E:Db4]~m3+_12+@-7#").unwrap();

        assert_eq!(values, vec![61.0, -3.0, 12.0, -7.0, -1.0]);
    }

    #[test]
    fn unmatched_signed_questions_default_to_minus_fifty() {
        let values = pattern_matching_continuous_position(&numeric(&[r"@([-\d]+)#", "/E:(x)"]), "nothing").unwrap();

        assert_eq!(values, vec![-50.0, -1.0]);
    }

    #[test]
    fn features_have_a_row_per_label() {
        let labels = load_labels(&["0 1 sil-a+k/J:1", "1 2 a-k+i/J:1"]).unwrap();
        let binary = vec![("a".to_string(), vec![Regex::new("-a\\+").unwrap()])];

        let features = linguistic_features(&labels, &binary, &numeric(&[r"/J:(\d+)"])).unwrap();

        assert_eq!(features, vec![vec![1.0, 1.0], vec![0.0, 1.0]]);
    }
}
