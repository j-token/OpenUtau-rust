use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Result};
use regex::Regex;

use crate::text;

#[derive(Clone, Debug)]
pub struct IniLine {
    pub file: Arc<str>,
    pub line_number: usize,
    pub line: String,
}

impl std::fmt::Display for IniLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "\"{}\"\nat line {}:\n\"{}\"", self.file, self.line_number + 1, self.line)
    }
}

#[derive(Clone, Debug, Default)]
pub struct IniBlock {
    pub header: String,
    pub lines: Vec<IniLine>,
}

/// `Ini.ReadBlocks`: groups non-empty lines into blocks starting at lines matching `header_pattern`.
pub fn read_blocks(text: &str, file: &str, header_pattern: &str, trim: bool) -> Result<Vec<IniBlock>> {
    let header_regex = Regex::new(header_pattern)?;
    let file: Arc<str> = Arc::from(file);
    let mut blocks: Vec<IniBlock> = Vec::new();
    for (line_number, raw) in text::lines(text).into_iter().enumerate() {
        let line = if trim { raw.trim() } else { raw };
        if line.is_empty() {
            continue;
        }
        let is_header = header_regex.is_match(line);
        if is_header {
            blocks.push(IniBlock { header: line.to_string(), lines: Vec::new() });
            continue;
        }
        let Some(block) = blocks.last_mut() else {
            bail!("Unexpected beginning of ust file.");
        };
        block.lines.push(IniLine { file: file.clone(), line_number, line: line.to_string() });
    }
    Ok(blocks)
}

/// Pure-Rust replacement for the Win32 private-profile wrapper `IniFileClass`.
/// Section and key names compare case-insensitively like the Win32 API; values are trimmed.
#[derive(Clone, Debug)]
pub struct IniFile {
    path: PathBuf,
}

impl IniFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        IniFile { path: path.into() }
    }

    fn read_lines(&self) -> Vec<String> {
        std::fs::read(&self.path)
            .map(|bytes| text::lines(&text::decode(&bytes, encoding_rs::UTF_8)).into_iter().map(String::from).collect())
            .unwrap_or_default()
    }

    fn section_header(line: &str) -> Option<&str> {
        let trimmed = line.trim();
        trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')).map(str::trim)
    }

    pub fn section_names(&self) -> Option<Vec<String>> {
        let names: Vec<String> =
            self.read_lines().iter().filter_map(|l| Self::section_header(l).map(String::from)).collect();
        (!names.is_empty()).then_some(names)
    }

    pub fn section_values(&self, section: &str) -> Option<Vec<String>> {
        let lines = self.read_lines();
        let mut in_section = false;
        let mut values = Vec::new();
        for line in &lines {
            if let Some(name) = Self::section_header(line) {
                in_section = name.eq_ignore_ascii_case(section);
                continue;
            }
            let trimmed = line.trim();
            if in_section && !trimmed.is_empty() && !trimmed.starts_with(';') {
                values.push(trimmed.to_string());
            }
        }
        (!values.is_empty()).then_some(values)
    }

    /// Entries whose key is at least two characters, like the C# `SectionValuesEx`.
    pub fn section_values_ex(&self, section: &str) -> Option<HashMap<String, String>> {
        let values = self.section_values(section)?;
        let mut map = HashMap::new();
        for entry in values {
            if let Some(pos) = entry.find('=') {
                if pos > 1 && pos + 1 < entry.len() {
                    map.insert(entry[..pos].to_string(), entry[pos + 1..].to_string());
                }
            }
        }
        Some(map)
    }

    pub fn get_key_value(&self, section: &str, key: &str) -> String {
        let lines = self.read_lines();
        let mut in_section = false;
        for line in &lines {
            if let Some(name) = Self::section_header(line) {
                in_section = name.eq_ignore_ascii_case(section);
                continue;
            }
            if !in_section {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    return v.trim().to_string();
                }
            }
        }
        String::new()
    }

    pub fn get_key_int_value(&self, section: &str, key: &str) -> i32 {
        let value = self.get_key_value(section, key);
        let digits: String = value.chars().enumerate().take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && *c == '-')).map(|(_, c)| c).collect();
        digits.parse().unwrap_or(-1)
    }

    pub fn set_key_value(&self, section: &str, key: &str, value: &str) -> bool {
        let mut lines = self.read_lines();
        let mut section_start = None;
        let mut section_end = lines.len();
        for (i, line) in lines.iter().enumerate() {
            if let Some(name) = Self::section_header(line) {
                if section_start.is_some() {
                    section_end = i;
                    break;
                }
                if name.eq_ignore_ascii_case(section) {
                    section_start = Some(i);
                }
            }
        }
        let entry = format!("{key}={value}");
        match section_start {
            None => {
                lines.push(format!("[{section}]"));
                lines.push(entry);
            }
            Some(start) => {
                let existing = (start + 1..section_end)
                    .find(|&i| lines[i].split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key)));
                match existing {
                    Some(i) => lines[i] = entry,
                    None => lines.insert(section_end, entry),
                }
            }
        }
        self.write_lines(&lines)
    }

    pub fn set_key_int_value(&self, section: &str, key: &str, value: i32) -> bool {
        self.set_key_value(section, key, &value.to_string())
    }

    /// Replaces a section's entries; `None` deletes the section.
    pub fn set_section_value(&self, section: &str, value: Option<&str>) -> bool {
        let lines = self.read_lines();
        let mut out = Vec::with_capacity(lines.len());
        let mut skipping = false;
        let mut replaced = false;
        for line in lines {
            if let Some(name) = Self::section_header(&line) {
                skipping = name.eq_ignore_ascii_case(section);
                if skipping {
                    replaced = true;
                    if let Some(value) = value {
                        out.push(format!("[{section}]"));
                        out.extend(value.split('\0').filter(|s| !s.is_empty()).map(String::from));
                    }
                    continue;
                }
            }
            if !skipping {
                out.push(line);
            }
        }
        if let (false, Some(value)) = (replaced, value) {
            out.push(format!("[{section}]"));
            out.extend(value.split('\0').filter(|s| !s.is_empty()).map(String::from));
        }
        self.write_lines(&out)
    }

    fn write_lines(&self, lines: &[String]) -> bool {
        let mut content = lines.join("\r\n");
        content.push_str("\r\n");
        std::fs::write(&self.path, content).is_ok()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_start_at_headers_and_skip_empty_lines() {
        let blocks = read_blocks("[#SETTING]\nTempo=120\n\n[#0000]\n Lyric=a \n", "a.ust", r"\[#\w+\]", true).unwrap();

        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].header, "[#SETTING]");
        assert_eq!(blocks[1].lines[0].line, "Lyric=a");
        assert_eq!(blocks[1].lines[0].line_number, 4);
    }

    #[test]
    fn content_before_first_header_is_an_error() {
        assert!(read_blocks("Tempo=120\n[#SETTING]", "a.ust", r"\[#\w+\]", true).is_err());
    }

    #[test]
    fn ini_file_reads_and_writes_keys() {
        let dir = tempfile::tempdir().unwrap();
        let ini = IniFile::new(dir.path().join("a.ini"));

        ini.set_key_value("Main", "Name", "x");
        ini.set_key_int_value("main", "Count", 3);

        assert_eq!(ini.get_key_value("MAIN", "name"), "x");
        assert_eq!(ini.get_key_int_value("Main", "Count"), 3);
        assert_eq!(ini.get_key_int_value("Main", "Missing"), -1);
        assert_eq!(ini.section_names(), Some(vec!["Main".to_string()]));
    }
}
