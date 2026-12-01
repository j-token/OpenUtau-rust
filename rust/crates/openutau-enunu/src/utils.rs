//! `EnunuUtils` (the UST the server reads) and helpers shared by the ENUNU crates' ports.

use std::path::Path;

use openutau_core::util::path_manager::PathManager;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnunuNote {
    pub lyric: String,
    pub length: i32,
    pub note_num: i32,
    pub note_index: i32,
    pub style_shift: i32,
    pub timbre: String,
    pub velocity: i32,
}

/// `StreamWriter.WriteLine` ends lines with `Environment.NewLine`.
const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// The UST text of `EnunuUtils.WriteUst`.
pub fn ust_text(notes: &[EnunuNote], tempo: f64, voice_dir: &str, cache_dir: &str, project: &str) -> String {
    let mut lines = vec![
        "[#SETTING]".to_string(),
        format!("Tempo={tempo}"),
        "Tracks=1".to_string(),
        format!("Project={project}"),
        format!("VoiceDir={voice_dir}"),
        format!("CacheDir={cache_dir}"),
        "Mode2=True".to_string(),
    ];
    for (i, note) in notes.iter().enumerate() {
        lines.push(format!("[#{i}]"));
        lines.push(format!("Lyric={}", note.lyric));
        lines.push(format!("Length={}", note.length));
        lines.push(format!("NoteNum={}", note.note_num));
        lines.push(format!("Velocity={}", note.velocity));
        let style_shift = if note.style_shift != 0 { format!("S{}", note.style_shift) } else { String::new() };
        lines.push(format!("Flags={}{style_shift}", note.timbre));
    }
    lines.push("[#TRACKEND]".to_string());
    let mut text = lines.join(NEW_LINE);
    text.push_str(NEW_LINE);
    text
}

/// `EnunuUtils.WriteUst`: Shift_JIS without BOM, as the server reads it.
pub fn write_ust(notes: &[EnunuNote], tempo: f64, voice_dir: &str, ust_path: &Path) -> anyhow::Result<()> {
    let cache_dir = PathManager::inst().cache_path.to_string_lossy().into_owned();
    let text = ust_text(notes, tempo, voice_dir, &cache_dir, &ust_path.to_string_lossy());
    std::fs::write(ust_path, encode_shift_jis(&text))?;
    Ok(())
}

/// .NET's Shift_JIS encoder writes `?` for characters it cannot map, where encoding_rs would write
/// an HTML character reference.
pub fn encode_shift_jis(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut buffer = [0u8; 4];
    for c in text.chars() {
        let (encoded, _, unmappable) = encoding_rs::SHIFT_JIS.encode(c.encode_utf8(&mut buffer));
        if unmappable {
            bytes.push(b'?');
        } else {
            bytes.extend_from_slice(&encoded);
        }
    }
    bytes
}

/// `File.ReadAllText(path, encoding)`: a byte order mark overrides `encoding`.
pub fn read_text(path: &Path, encoding: &'static encoding_rs::Encoding) -> anyhow::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(encoding.decode(&bytes).0.into_owned())
}

/// `File.ReadLines`: lines end at "\r\n", "\r" or "\n", and a final line break starts no line.
pub fn read_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split("\r\n").flat_map(|line| line.split(['\r', '\n'])).collect();
    if text.ends_with(['\r', '\n']) {
        lines.pop();
    }
    lines
}

/// .NET `string.Split()` without arguments: every whitespace character separates, empty parts kept.
pub fn split_whitespace_keep_empty(text: &str) -> Vec<&str> {
    text.split(char::is_whitespace).collect()
}

/// The byte layout of .NET `BinaryWriter`, hashed with xxHash64 like the C# cache keys.
#[derive(Default)]
pub struct HashWriter {
    bytes: Vec<u8>,
}

impl HashWriter {
    /// `BinaryWriter.Write(string)`: a 7-bit encoded UTF-8 byte length, then the bytes.
    pub fn string(&mut self, value: &str) {
        let mut length = value.len() as u32;
        while length >= 0x80 {
            self.bytes.push((length as u8) | 0x80);
            length >>= 7;
        }
        self.bytes.push(length as u8);
        self.bytes.extend_from_slice(value.as_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn f32(&mut self, value: f32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn f64(&mut self, value: f64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn bool(&mut self, value: bool) {
        self.bytes.push(value as u8);
    }

    pub fn digest(&self) -> u64 {
        xxhash_rust::xxh64::xxh64(&self.bytes, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ust_lists_settings_then_one_block_per_note() {
        let notes = [
            EnunuNote { lyric: "R".into(), length: 240, note_num: 60, ..Default::default() },
            EnunuNote { lyric: "あ".into(), length: 480, note_num: 62, velocity: 100, timbre: "B".into(), style_shift: -2, ..Default::default() },
        ];

        let text = ust_text(&notes, 120.5, "V", "C", "p.tmp");

        let expected = [
            "[#SETTING]", "Tempo=120.5", "Tracks=1", "Project=p.tmp", "VoiceDir=V", "CacheDir=C", "Mode2=True",
            "[#0]", "Lyric=R", "Length=240", "NoteNum=60", "Velocity=0", "Flags=",
            "[#1]", "Lyric=あ", "Length=480", "NoteNum=62", "Velocity=100", "Flags=BS-2",
            "[#TRACKEND]", "",
        ];
        assert_eq!(text, expected.join(NEW_LINE));
    }

    #[test]
    fn whole_tempo_has_no_decimal_point() {
        let text = ust_text(&[], 120.0, "", "", "");

        assert!(text.contains("Tempo=120\r\n") || text.contains("Tempo=120\n"));
    }

    #[test]
    fn shift_jis_writes_question_marks_for_unmappable_characters() {
        assert_eq!(encode_shift_jis("あa😀"), vec![0x82, 0xa0, b'a', b'?']);
    }

    #[test]
    fn read_lines_drops_only_the_final_line_break() {
        assert_eq!(read_lines("a\r\n\nb\rc\n"), vec!["a", "", "b", "c"]);
        assert_eq!(read_lines("a"), vec!["a"]);
    }

    #[test]
    fn hash_writer_prefixes_strings_with_their_byte_length() {
        let mut writer = HashWriter::default();

        writer.string("あ");

        assert_eq!(writer.bytes, vec![3, 0xe3, 0x81, 0x82]);
    }
}
