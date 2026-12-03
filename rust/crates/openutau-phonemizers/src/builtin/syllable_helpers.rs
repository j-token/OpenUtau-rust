//! Idioms shared by the syllable-based European, English and English-to-Japanese phonemizers.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::base::syllable_based::{default_validate_alias, SyllableBased};
use crate::g2p::{G2pDictionary, G2pRef};

/// `"a=b;c=d".Split(';').Select(Split('=')).Where(Length == 2 && [0] != [1])`, in table order.
pub(crate) fn replacement_pairs(table: &str, entry_separator: char) -> Vec<(String, String)> {
    table
        .split(entry_separator)
        .filter_map(|entry| {
            let parts: Vec<&str> = entry.split('=').collect();
            (parts.len() == 2 && parts[0] != parts[1]).then(|| (parts[0].to_string(), parts[1].to_string()))
        })
        .collect()
}

pub(crate) fn replacement_map(table: &str, entry_separator: char) -> HashMap<String, String> {
    replacement_pairs(table, entry_separator).into_iter().collect()
}

pub(crate) fn split_list(list: &str, separator: char) -> Vec<String> {
    list.split(separator).map(String::from).collect()
}

/// The common `ValidateAlias` override: keep an existing alias, take the base fallback when it exists,
/// otherwise apply `adjust` to the base result.
pub(crate) fn validate_alias_then<T: SyllableBased + ?Sized>(
    this: &T,
    alias: &str,
    tone: i32,
    adjust: impl FnOnce(String) -> String,
) -> String {
    if this.has_oto(alias, tone) {
        return alias.to_string();
    }
    let base_resolved = default_validate_alias(this, alias, tone);
    if !base_resolved.is_empty() && base_resolved != alias {
        if this.has_oto(&base_resolved, tone) {
            return base_resolved;
        }
        return adjust(base_resolved);
    }
    adjust(alias.to_string())
}

/// `G2pDictionary.NewBuilder().Load(File.ReadAllText(path)).Build()`, logging failures like the C# callers.
pub(crate) fn load_yaml_dictionary(path: &Path) -> Option<G2pRef> {
    if !path.exists() {
        return None;
    }
    let loaded = std::fs::read(path).map_err(anyhow::Error::from).and_then(|bytes| {
        let mut builder = G2pDictionary::builder();
        builder.load(&String::from_utf8_lossy(&bytes))?;
        Ok(builder.build())
    });
    match loaded {
        Ok(dictionary) => Some(Arc::new(dictionary)),
        Err(e) => {
            log::error!("Failed to load {}: {e:#}", path.display());
            None
        }
    }
}

/// The singer folder dictionary `file_name`, when the singer is found and loaded.
pub(crate) fn singer_yaml_dictionary<T: SyllableBased + ?Sized>(this: &T, file_name: &str) -> Option<G2pRef> {
    let singer = this.base().singer.as_ref().filter(|s| s.found() && s.loaded())?;
    load_yaml_dictionary(&Path::new(&singer.location()).join(file_name))
}

/// `string.Join("", cc.Skip(start).Take(count))`.
pub(crate) fn joined(cc: &[String], start: usize, count: usize) -> String {
    cc.iter().skip(start).take(count).map(String::as_str).collect()
}

/// `Regex.IsMatch(alias, (?<![a-zA-Z])symbol(?![a-zA-Z]))`: the symbol not glued to other letters.
pub(crate) fn contains_standalone_symbol(alias: &str, symbol: &str) -> bool {
    alias.char_indices().any(|(start, _)| {
        if !alias[start..].starts_with(symbol) {
            return false;
        }
        let before = alias[..start].chars().next_back();
        let after = alias[start + symbol.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphabetic()) && !after.is_some_and(|c| c.is_ascii_alphabetic())
    })
}

/// The prefixes of `s` from longest to shortest, like C# `s.Substring(0, len)` for `len = s.Length..1`.
pub(crate) fn prefixes_longest_first(s: &str) -> impl Iterator<Item = &str> {
    let mut ends: Vec<usize> = s.char_indices().map(|(i, c)| i + c.len_utf8()).collect();
    ends.reverse();
    ends.into_iter().map(move |end| &s[..end])
}

/// `cc[index]` for C# loops that can step one past the end; the C# code throws there.
pub(crate) fn at(cc: &[String], index: usize) -> &str {
    cc.get(index).map(String::as_str).unwrap_or("")
}

/// The consonant pass of the to-Japanese phonemizers: a doubled consonant becomes one, and two
/// consonants that spell a listed cluster become that cluster.
pub(crate) fn merge_special_clusters(cc: &[String], clusters: &[&str]) -> Vec<String> {
    let mut merged = Vec::new();
    let mut i = 0;
    while i < cc.len() {
        let Some(next) = cc.get(i + 1) else {
            merged.push(cc[i].clone());
            break;
        };
        if cc[i] == *next {
            merged.push(cc[i].clone());
            i += 2;
            continue;
        }
        let diphone = format!("{}{next}", cc[i]);
        if clusters.contains(&diphone.as_str()) {
            merged.push(diphone);
            i += 2;
        } else {
            merged.push(cc[i].clone());
            i += 1;
        }
    }
    merged
}
