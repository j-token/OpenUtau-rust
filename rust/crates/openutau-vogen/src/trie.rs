//! `TrieNode`: a dictionary of hanzi phrases and their readings.

use std::collections::HashMap;

use openutau_core::api::to_unicode_elements;

#[derive(Default)]
pub struct TrieNode {
    children: HashMap<String, TrieNode>,
    pinyins: Option<Vec<String>>,
}

impl TrieNode {
    /// Reads `hanzi,reading,...` lines after a header. Lines are inserted last first, so the
    /// first line of a duplicate phrase wins.
    pub fn load_dictionary(lines: &[&str]) -> TrieNode {
        let mut root = TrieNode::default();
        for line in lines.iter().skip(1).rev() {
            let parts: Vec<&str> = line.trim().split(',').collect();
            if parts.len() >= 2 {
                let pinyins = parts[1].split(char::is_whitespace).map(String::from).collect();
                root.insert(&to_unicode_elements(parts[0]), pinyins);
            }
        }
        root
    }

    fn insert(&mut self, hanzi: &[String], pinyins: Vec<String>) {
        let mut node = self;
        for element in hanzi {
            node = node.children.entry(element.clone()).or_default();
        }
        node.pinyins = Some(pinyins);
    }

    /// The readings of the longest phrase in the dictionary that `text` starts with.
    pub fn query(&self, text: &[String]) -> Option<&[String]> {
        let mut pinyins = None;
        let mut node = self;
        for element in text {
            let Some(child) = node.children.get(element) else {
                break;
            };
            if let Some(found) = &child.pinyins {
                pinyins = Some(found.as_slice());
            }
            node = child;
        }
        pinyins
    }
}

/// C# splits the resource on "\r\n", "\r" and "\n".
pub fn split_lines(text: &str) -> Vec<&str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.split("\r\n").flat_map(|line| line.split(['\r', '\n'])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn query_returns_the_longest_known_phrase() {
        let trie = TrieNode::load_dictionary(&["ch,yue", "香,hoeng1", "香港,hoeng1 gong2"]);

        assert_eq!(trie.query(&strings(&["香", "港", "人"])).unwrap(), strings(&["hoeng1", "gong2"]).as_slice());
        assert_eq!(trie.query(&strings(&["香", "蕉"])).unwrap(), strings(&["hoeng1"]).as_slice());
        assert!(trie.query(&strings(&["蕉"])).is_none());
    }

    #[test]
    fn first_line_of_a_duplicate_phrase_wins() {
        let trie = TrieNode::load_dictionary(&["ch,yue", "行,hang4", "行,hong4"]);

        assert_eq!(trie.query(&strings(&["行"])).unwrap(), strings(&["hang4"]).as_slice());
    }

    #[test]
    fn split_lines_accepts_mixed_line_breaks() {
        assert_eq!(split_lines("a\r\nb\rc\nd"), vec!["a", "b", "c", "d"]);
    }
}
