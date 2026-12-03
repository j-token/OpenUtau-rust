pub mod music_math;
pub mod note_presets;
pub mod path_manager;
pub mod pre_render_hold;
pub mod preferences;
pub mod time_axis;
pub mod yaml_bool;

pub use time_axis::TimeAxis;

use std::borrow::Cow;
use std::path::Path;

/// Serializer output with .NET's `Environment.NewLine` breaks, as YamlDotNet and System.Text.Json
/// write them. Line breaks inside values are escaped by both formats, so every `\n` is one.
pub fn with_platform_newlines(text: &str) -> Cow<'_, str> {
    if cfg!(windows) {
        Cow::Owned(text.replace('\n', "\r\n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// What `File.WriteAllText(path, text, Encoding.UTF8)` writes for serializer output: a byte order
/// mark, then the text with platform line breaks.
pub fn write_utf8_with_bom(path: &Path, text: &str) -> std::io::Result<()> {
    let text = with_platform_newlines(text);
    let mut bytes = Vec::with_capacity(3 + text.len());
    bytes.extend_from_slice(b"\xEF\xBB\xBF");
    bytes.extend_from_slice(text.as_bytes());
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_written_like_dotnet_starts_with_a_byte_order_mark_and_uses_platform_line_breaks() {
        let dir = std::env::temp_dir().join(format!("ou-util-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.yaml");

        write_utf8_with_bom(&path, "a: 1\nb: 2\n").unwrap();

        let expected: &[u8] = if cfg!(windows) { b"\xEF\xBB\xBFa: 1\r\nb: 2\r\n" } else { b"\xEF\xBB\xBFa: 1\nb: 2\n" };
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

const WINDOWS_TO_UNIX_EPOCH_100NS: i64 = 116_444_736_000_000_000;

/// Equivalent of .NET `DateTime.Now.ToFileTimeUtc()`: 100ns intervals since 1601-01-01 UTC.
/// Used as a monotonic-ish revision stamp, never displayed.
pub fn now_file_time_utc() -> i64 {
    use std::sync::atomic::{AtomicI64, Ordering};
    static LAST: AtomicI64 = AtomicI64::new(0);
    let since_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let now = WINDOWS_TO_UNIX_EPOCH_100NS + (since_unix.as_nanos() / 100) as i64;
    // Two requests in the same 100ns tick must still get distinct stamps.
    let mut last = LAST.load(Ordering::Relaxed);
    loop {
        let next = now.max(last + 1);
        match LAST.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(actual) => last = actual,
        }
    }
}
