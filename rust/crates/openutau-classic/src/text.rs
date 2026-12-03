//! .NET text I/O semantics the voicebank files depend on: encoding names, BOM detection,
//! `StreamReader.ReadLine` line splitting and `StreamWriter` preambles.

use std::path::{Component, Path, PathBuf, MAIN_SEPARATOR};

use encoding_rs::{Encoding, BIG5, EUC_KR, GBK, SHIFT_JIS, UTF_16BE, UTF_16LE, UTF_8};
use openutau_core::ustx::TextEncoding;

/// `Encoding.GetEncoding(name)`: WHATWG labels plus the .NET names that differ from them.
pub fn encoding_for_name(name: &str) -> Option<&'static Encoding> {
    let label = name.trim();
    let alias = match label.to_ascii_lowercase().as_str() {
        "cp932" | "ms932" | "shift-jis" | "sjis" => Some(SHIFT_JIS),
        "cp936" | "ms936" => Some(GBK),
        "cp949" | "uhc" | "ks_c_5601-1987" => Some(EUC_KR),
        "cp950" => Some(BIG5),
        "utf8" => Some(UTF_8),
        "unicode" | "utf-16le" => Some(UTF_16LE),
        "unicodefffe" => Some(UTF_16BE),
        _ => None,
    };
    alias.or_else(|| Encoding::for_label(label.as_bytes()))
}

pub fn encoding_for_code_page(code_page: u32) -> Option<&'static Encoding> {
    Some(match code_page {
        932 => SHIFT_JIS,
        936 => GBK,
        949 => EUC_KR,
        950 => BIG5,
        65001 => UTF_8,
        1200 => UTF_16LE,
        1201 => UTF_16BE,
        _ => return None,
    })
}

/// The .NET `Encoding.WebName`, which is what character.yaml stores.
pub fn web_name(encoding: &'static Encoding) -> String {
    if encoding == SHIFT_JIS {
        "shift_jis".into()
    } else if encoding == GBK {
        "gb2312".into()
    } else if encoding == EUC_KR {
        "ks_c_5601-1987".into()
    } else if encoding == UTF_16LE {
        "utf-16".into()
    } else if encoding == UTF_16BE {
        "utf-16BE".into()
    } else {
        encoding.name().to_ascii_lowercase()
    }
}

pub fn to_text_encoding(encoding: &'static Encoding) -> TextEncoding {
    if encoding == UTF_8 {
        TextEncoding::Utf8
    } else if encoding == SHIFT_JIS {
        TextEncoding::ShiftJis
    } else if encoding == GBK {
        TextEncoding::Gbk
    } else if encoding == EUC_KR {
        TextEncoding::EucKr
    } else if encoding == BIG5 {
        TextEncoding::Big5
    } else {
        TextEncoding::Other(encoding)
    }
}

/// `new StreamReader(stream, encoding)`: a byte order mark overrides `encoding`.
pub fn decode(bytes: &[u8], encoding: &'static Encoding) -> String {
    let (text, actual, had_errors) = encoding.decode(bytes);
    if had_errors && actual == SHIFT_JIS {
        return decode_cp932(bytes);
    }
    text.into_owned()
}

/// .NET's code page 932 on bytes Shift_JIS cannot map: a lead byte and the byte after it
/// become the code page's default character together, where WHATWG keeps an ASCII trail byte.
fn decode_cp932(bytes: &[u8]) -> String {
    const DEFAULT_CHAR: char = '\u{30FB}';
    let mut text = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let is_lead = matches!(bytes[i], 0x81..=0x9F | 0xE0..=0xFC);
        let len = if is_lead && i + 1 < bytes.len() { 2 } else { 1 };
        match SHIFT_JIS.decode_without_bom_handling_and_without_replacement(&bytes[i..i + len]) {
            Some(decoded) => text.push_str(&decoded),
            None if len == 2 => text.push(DEFAULT_CHAR),
            None => text.push('\u{FFFD}'),
        }
        i += len;
    }
    text
}

pub fn read_text(path: &Path, encoding: &'static Encoding) -> std::io::Result<String> {
    Ok(decode(&std::fs::read(path)?, encoding))
}

/// `StreamReader.ReadLine` until end of stream: lines end at `\r\n`, `\n` or `\r`,
/// and a trailing line break does not start another line.
pub fn lines(text: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                result.push(&text[start..i]);
                i += 1;
                start = i;
            }
            b'\r' => {
                result.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < bytes.len() {
        result.push(&text[start..]);
    }
    result
}

/// `StreamWriter(stream, encoding)` on a new stream: writes the preamble of UTF-8 and UTF-16,
/// and replaces characters the encoding cannot represent with `?`.
pub fn encode_with_preamble(text: &str, encoding: &'static Encoding) -> Vec<u8> {
    if encoding == UTF_16LE {
        let mut out = vec![0xFF, 0xFE];
        text.encode_utf16().for_each(|u| out.extend_from_slice(&u.to_le_bytes()));
        return out;
    }
    if encoding == UTF_16BE {
        let mut out = vec![0xFE, 0xFF];
        text.encode_utf16().for_each(|u| out.extend_from_slice(&u.to_be_bytes()));
        return out;
    }
    if encoding == UTF_8 {
        let mut out = vec![0xEF, 0xBB, 0xBF];
        out.extend_from_slice(text.as_bytes());
        return out;
    }
    encode_lossy(text, encoding)
}

fn encode_lossy(text: &str, encoding: &'static Encoding) -> Vec<u8> {
    let mut encoder = encoding.new_encoder();
    let mut out = Vec::with_capacity(text.len() * 2);
    let mut rest = text;
    loop {
        let needed = encoder.max_buffer_length_from_utf8_without_replacement(rest.len()).unwrap_or(rest.len() * 4 + 16);
        out.reserve(needed);
        let (result, read) = encoder.encode_from_utf8_to_vec_without_replacement(rest, &mut out, true);
        rest = &rest[read..];
        match result {
            encoding_rs::EncoderResult::InputEmpty => return out,
            encoding_rs::EncoderResult::OutputFull => {}
            encoding_rs::EncoderResult::Unmappable(_) => out.push(b'?'),
        }
    }
}

/// `Path.GetRelativePath(base, path)` for absolute paths.
pub fn relative_path(base: &Path, path: &Path) -> String {
    let base: Vec<Component> = base.components().collect();
    let target: Vec<Component> = path.components().collect();
    let same = |a: &Component, b: &Component| {
        if cfg!(windows) {
            a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
        } else {
            a == b
        }
    };
    let common = base.iter().zip(target.iter()).take_while(|(a, b)| same(a, b)).count();
    if common == 0 {
        return path.to_string_lossy().into_owned();
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..base.len() {
        parts.push("..".into());
    }
    for c in &target[common..] {
        parts.push(c.as_os_str().to_string_lossy().into_owned());
    }
    if parts.is_empty() {
        return ".".into();
    }
    parts.join(&MAIN_SEPARATOR.to_string())
}

pub fn dir_of(file: &Path) -> PathBuf {
    file.parent().map(Path::to_path_buf).unwrap_or_default()
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn file_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `Path.GetExtension`, including the dot; empty when there is none.
pub fn extension(path: &str) -> &str {
    let name_start = path.rfind(['/', '\\']).map(|i| i + 1).unwrap_or(0);
    match path[name_start..].rfind('.') {
        Some(dot) if name_start + dot + 1 < path.len() => &path[name_start + dot..],
        _ => "",
    }
}

/// Files directly in `dir` whose name matches `matches`, sorted by name.
pub fn list_files(dir: &Path, matches: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter(|e| matches(&e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

pub fn list_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> =
        entries.flatten().filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).map(|e| e.path()).collect();
    dirs.sort();
    dirs
}

/// File name comparison as the OS does it: case-insensitive on Windows and macOS.
pub fn file_name_eq(a: &str, b: &str) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

pub fn has_extension(name: &str, ext: &str) -> bool {
    let actual = extension(name);
    actual.len() > 1 && file_name_eq(&actual[1..], ext)
}

/// .NET `string.Length`: UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `double.ToString()` as .NET Core writes it (shortest round-trip, invariant).
pub fn format_double(value: f64) -> String {
    openutau_core::format::yaml_writer::format_float(value, value.to_string())
}

/// `double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture)`.
pub fn parse_double(s: &str) -> Option<f64> {
    let trimmed = s.trim();
    let unsigned = trimmed.trim_start_matches(['+', '-']);
    if unsigned.eq_ignore_ascii_case("inf") || unsigned.is_empty() {
        return None;
    }
    trimmed.parse::<f64>().ok()
}

/// `float.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture)`. Parsed directly as `f32`
/// so the value is not rounded twice.
pub fn parse_float(s: &str) -> Option<f32> {
    let trimmed = s.trim();
    let unsigned = trimmed.trim_start_matches(['+', '-']);
    if unsigned.eq_ignore_ascii_case("inf") || unsigned.is_empty() {
        return None;
    }
    trimmed.parse::<f32>().ok()
}

/// `int.TryParse(s)` with the invariant culture: surrounding whitespace and a leading sign are allowed.
pub fn parse_int(s: &str) -> Option<i32> {
    s.trim().parse::<i32>().ok()
}

/// `Environment.NewLine`, which `StreamWriter.WriteLine` ends lines with.
pub const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// `float.ToString()` as .NET Core writes it (shortest round-trip, invariant): `E` notation when
/// the decimal point falls past `max(digits, 7)` places or before the fourth decimal.
pub fn format_single(value: f32) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    format_general(&format!("{value:e}"), 7)
}

/// Lays out Rust's shortest `{:e}` digits the way .NET's general format does for a type of `precision` digits.
fn format_general(scientific: &str, precision: i32) -> String {
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    if digits.chars().all(|c| c == '0') {
        return format!("{sign}0");
    }
    let digit_count = digits.len() as i32;
    let point = exponent + 1;
    if point > digit_count.max(precision) || point < -3 {
        let fraction = if digits.len() > 1 { format!(".{}", &digits[1..]) } else { String::new() };
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        return format!("{sign}{}{fraction}E{exponent_sign}{:02}", &digits[..1], exponent.abs());
    }
    if point <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-point) as usize))
    } else if point >= digit_count {
        format!("{sign}{digits}{}", "0".repeat((point - digit_count) as usize))
    } else {
        let split = point as usize;
        format!("{sign}{}.{}", &digits[..split], &digits[split..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_follow_stream_reader() {
        assert_eq!(lines("a\r\nb\rc\n"), vec!["a", "b", "c"]);
        assert_eq!(lines("a\n\nb"), vec!["a", "", "b"]);
        assert!(lines("").is_empty());
        assert_eq!(lines("\n"), vec![""]);
    }

    #[test]
    fn utf8_bom_overrides_shift_jis() {
        assert_eq!(decode(b"\xEF\xBB\xBFname=a", SHIFT_JIS), "name=a");
    }

    #[test]
    fn utf8_name_read_as_shift_jis_turns_an_unmapped_pair_into_one_middle_dot() {
        let utf8_name = "_あ0.wav".as_bytes();

        let decoded = decode(utf8_name, SHIFT_JIS);

        assert_eq!(decoded, "_縺・.wav");
    }

    #[test]
    fn unmappable_characters_become_question_marks() {
        assert_eq!(encode_with_preamble("a한b", SHIFT_JIS), b"a?b");
    }

    #[test]
    fn relative_path_of_same_dir_is_dot() {
        let base = Path::new(if cfg!(windows) { "C:\\a\\b" } else { "/a/b" });
        assert_eq!(relative_path(base, base), ".");
        assert_eq!(relative_path(base, &base.join("c").join("d")), format!("c{MAIN_SEPARATOR}d"));
    }

    #[test]
    fn extension_includes_dot() {
        assert_eq!(extension("dir.x/a.wav"), ".wav");
        assert_eq!(extension("dir.x/a"), "");
        assert_eq!(extension("a."), "");
    }

    #[test]
    fn doubles_format_like_dotnet() {
        assert_eq!(format_double(0.0), "0");
        assert_eq!(format_double(500.0), "500");
        assert_eq!(format_double(12.5), "12.5");
    }

    #[test]
    fn singles_format_like_dotnet() {
        assert_eq!(format_single(70.0), "70");
        assert_eq!(format_single(-20.7), "-20.7");
        assert_eq!(format_single(93.75), "93.75");
        assert_eq!(format_single(0.0001), "0.0001");
        assert_eq!(format_single(0.00001), "1E-05");
        assert_eq!(format_single(1e7), "1E+07");
        assert_eq!(format_single(16777216.0), "16777216");
        assert_eq!(format_single(-0.0), "-0");
    }

    #[test]
    fn numbers_parse_like_dotnet() {
        assert_eq!(parse_float(" -20.7 "), Some(-20.7));
        assert_eq!(parse_float(""), None);
        assert_eq!(parse_int(" +12 "), Some(12));
        assert_eq!(parse_int("0001"), Some(1));
        assert_eq!(parse_int("INSERT"), None);
    }
}
