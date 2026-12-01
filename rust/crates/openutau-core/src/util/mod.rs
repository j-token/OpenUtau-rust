pub mod music_math;
pub mod note_presets;
pub mod path_manager;
pub mod pre_render_hold;
pub mod preferences;
pub mod time_axis;

pub use time_axis::TimeAxis;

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
