//! `Program.InitLogging` and `DeveloperViewModel.Sink`: Information and above go to the day's
//! log file, and the developer window's sink keeps Error and above, or every level while the
//! window is open.
//!
//! Only the app's own crates log here, as only the app's code writes to Serilog in the original.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use log::LevelFilter;
use parking_lot::Mutex;

/// Serilog's `LogEventLevel`, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Verbose,
    Debug,
    Information,
    Warning,
    Error,
    Fatal,
}

impl Level {
    pub const ALL: [Level; 6] = [Level::Verbose, Level::Debug, Level::Information, Level::Warning, Level::Error, Level::Fatal];

    fn from_log(level: log::Level) -> Level {
        match level {
            log::Level::Trace => Level::Verbose,
            log::Level::Debug => Level::Debug,
            log::Level::Info => Level::Information,
            log::Level::Warn => Level::Warning,
            log::Level::Error => Level::Error,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Verbose => "Verbose",
            Level::Debug => "Debug",
            Level::Information => "Information",
            Level::Warning => "Warning",
            Level::Error => "Error",
            Level::Fatal => "Fatal",
        }
    }

    /// `{Level:u3}`.
    fn abbreviation(self) -> &'static str {
        match self {
            Level::Verbose => "VRB",
            Level::Debug => "DBG",
            Level::Information => "INF",
            Level::Warning => "WRN",
            Level::Error => "ERR",
            Level::Fatal => "FTL",
        }
    }
}

/// A moment in local time with its offset from UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millisecond: u16,
    pub offset_minutes: i32,
}

impl LocalTime {
    /// `zzz`: `+09:00`.
    fn offset(&self) -> String {
        let sign = if self.offset_minutes < 0 { '-' } else { '+' };
        let minutes = self.offset_minutes.abs();
        format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

#[derive(Debug)]
pub struct LogEvent {
    pub time: LocalTime,
    pub level: Level,
    pub message: String,
}

impl LogEvent {
    /// `LogEventConverter`: `[{Timestamp:HH:mm:ss} {Level:u3}] {Message:lj}`, without the
    /// trailing line break.
    pub fn display_text(&self) -> String {
        let t = &self.time;
        let text = format!("[{:02}:{:02}:{:02} {}] {}", t.hour, t.minute, t.second, self.level.abbreviation(), self.message);
        text.trim_end().to_string()
    }

    /// `DeveloperViewModel.Matches`.
    pub fn matches(&self, lowest: Level, filter: &str) -> bool {
        self.level >= lowest && (filter.is_empty() || self.message.to_lowercase().contains(&filter.to_lowercase()))
    }

    /// The file sink's default template: `{Timestamp:yyyy-MM-dd HH:mm:ss.fff zzz} [{Level:u3}] {Message:lj}`.
    fn file_line(&self) -> String {
        let t = &self.time;
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {} [{}] {}\r\n",
            t.year,
            t.month,
            t.day,
            t.hour,
            t.minute,
            t.second,
            t.millisecond,
            t.offset(),
            self.level.abbreviation(),
            self.message
        )
    }
}

/// What the developer window hears about the sink's list.
pub enum SinkChange {
    /// One event, put at the top when the log is in reverse order.
    Added { event: Arc<LogEvent>, at_top: bool },
    /// The list was cleared or reordered.
    Reset,
}

struct Sink {
    events: Vec<Arc<LogEvent>>,
    reversed: bool,
    listener: Option<UnboundedSender<SinkChange>>,
}

static SINK: Mutex<Sink> = Mutex::new(Sink { events: Vec::new(), reversed: true, listener: None });
static SINK_LEVEL: AtomicU8 = AtomicU8::new(Level::Error as u8);

struct DayFile {
    date: (u16, u16, u16),
    file: File,
}

struct Logger {
    file: Mutex<Option<DayFile>>,
}

impl Logger {
    /// `RollingInterval.Day`: `log.txt` becomes `log20261202.txt`.
    fn write_file(&self, event: &LogEvent) {
        let t = event.time;
        let date = (t.year, t.month, t.day);
        let mut day_file = self.file.lock();
        if day_file.as_ref().is_none_or(|open| open.date != date) {
            *day_file = open_day_file(t).map(|file| DayFile { date, file });
        }
        if let Some(open) = day_file.as_mut() {
            let _ = open.file.write_all(event.file_line().as_bytes());
        }
    }
}

fn open_day_file(t: LocalTime) -> Option<File> {
    let logs = openutau_core::util::path_manager::PathManager::inst().logs_path();
    std::fs::create_dir_all(&logs).ok()?;
    let path = logs.join(format!("log{:04}{:02}{:02}.txt", t.year, t.month, t.day));
    OpenOptions::new().create(true).append(true).open(path).ok()
}

fn is_app_target(target: &str) -> bool {
    target.get(..8).is_some_and(|prefix| prefix.eq_ignore_ascii_case("openutau"))
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        is_app_target(metadata.target())
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = Level::from_log(record.level());
        let event = LogEvent { time: now(), level, message: record.args().to_string() };
        if level >= Level::Information {
            self.write_file(&event);
        }
        if level as u8 >= SINK_LEVEL.load(Ordering::Relaxed) {
            emit(Arc::new(event));
        }
    }

    fn flush(&self) {}
}

fn emit(event: Arc<LogEvent>) {
    let mut sink = SINK.lock();
    let at_top = sink.reversed;
    if at_top {
        sink.events.insert(0, event.clone());
    } else {
        sink.events.push(event.clone());
    }
    if let Some(listener) = &sink.listener {
        let _ = listener.unbounded_send(SinkChange::Added { event, at_top });
    }
}

/// Installs the logger and the hook that logs panics, like the original's handler of
/// unhandled exceptions.
pub fn init() {
    if log::set_boxed_logger(Box::new(Logger { file: Mutex::new(None) })).is_err() {
        return;
    }
    log::set_max_level(LevelFilter::Info);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("Unhandled exception\n{info}");
        previous(info);
    }));
}

/// Applies `ReverseLogOrder`, read only after `init` so that startup can copy prefs first.
pub fn apply_preferences() {
    let reversed = openutau_core::util::preferences::get().reverse_log_order;
    let mut sink = SINK.lock();
    if sink.reversed != reversed {
        sink.events.reverse();
        sink.reversed = reversed;
    }
}

/// `DeveloperViewModel.Attach`: every level reaches the sink until [`detach`], and the
/// external tools' output is logged too. Returns the events so far.
pub fn attach(listener: UnboundedSender<SinkChange>) -> Vec<Arc<LogEvent>> {
    openutau_render::classic::DEBUG_SWITCH.store(true, Ordering::Relaxed);
    SINK_LEVEL.store(Level::Verbose as u8, Ordering::Relaxed);
    log::set_max_level(LevelFilter::Trace);
    let mut sink = SINK.lock();
    sink.listener = Some(listener);
    sink.events.clone()
}

pub fn detach() {
    openutau_render::classic::DEBUG_SWITCH.store(false, Ordering::Relaxed);
    SINK_LEVEL.store(Level::Error as u8, Ordering::Relaxed);
    log::set_max_level(LevelFilter::Info);
    SINK.lock().listener = None;
}

pub fn events() -> Vec<Arc<LogEvent>> {
    SINK.lock().events.clone()
}

pub fn clear() {
    let mut sink = SINK.lock();
    sink.events.clear();
    notify_reset(&sink);
}

/// `Sink.ReverseOrder`: flips the order for this session; the preference stays as it is.
pub fn reverse_order() {
    let mut sink = SINK.lock();
    sink.reversed = !sink.reversed;
    sink.events.reverse();
    notify_reset(&sink);
}

fn notify_reset(sink: &Sink) {
    if let Some(listener) = &sink.listener {
        let _ = listener.unbounded_send(SinkChange::Reset);
    }
}

/// `Sink.ToString`: `{Timestamp} : {Level} : {Message}` per line, the timestamp in the
/// user's short date and long time format.
pub fn copy_text() -> String {
    SINK.lock()
        .events
        .iter()
        .map(|event| format!("{} {} : {} : {}\r\n", native::general_date_time(&event.time), event.time.offset(), event.level.name(), event.message))
        .collect()
}

fn now() -> LocalTime {
    native::now()
}

#[cfg(windows)]
mod native {
    use std::ptr::null;

    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, DATE_SHORTDATE};
    use windows_sys::Win32::System::SystemInformation::GetSystemTime;
    use windows_sys::Win32::System::Time::{SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};

    use super::LocalTime;

    const TICKS_PER_MINUTE: i64 = 600_000_000;

    fn ticks(time: &SYSTEMTIME) -> i64 {
        let mut file_time = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        // SAFETY: both structs outlive the call.
        unsafe { SystemTimeToFileTime(time, &mut file_time) };
        ((file_time.dwHighDateTime as i64) << 32) | file_time.dwLowDateTime as i64
    }

    pub fn now() -> LocalTime {
        // SAFETY: SYSTEMTIME is plain data, and both structs outlive the calls.
        let (utc, local) = unsafe {
            let mut utc: SYSTEMTIME = std::mem::zeroed();
            GetSystemTime(&mut utc);
            let mut local = utc;
            SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local);
            (utc, local)
        };
        LocalTime {
            year: local.wYear,
            month: local.wMonth,
            day: local.wDay,
            hour: local.wHour,
            minute: local.wMinute,
            second: local.wSecond,
            millisecond: local.wMilliseconds,
            offset_minutes: ((ticks(&local) - ticks(&utc)) / TICKS_PER_MINUTE) as i32,
        }
    }

    /// .NET's `G` format of the current culture, which follows the user's settings.
    pub fn general_date_time(time: &LocalTime) -> String {
        let system_time = SYSTEMTIME {
            wYear: time.year,
            wMonth: time.month,
            wDayOfWeek: 0,
            wDay: time.day,
            wHour: time.hour,
            wMinute: time.minute,
            wSecond: time.second,
            wMilliseconds: time.millisecond,
        };
        let mut date = [0u16; 128];
        let mut clock = [0u16; 128];
        // SAFETY: the buffers' lengths are passed with them, and a null locale is the user's.
        let (date_len, clock_len) = unsafe {
            (
                GetDateFormatEx(null(), DATE_SHORTDATE, &system_time, null(), date.as_mut_ptr(), date.len() as i32, null()),
                GetTimeFormatEx(null(), 0, &system_time, null(), clock.as_mut_ptr(), clock.len() as i32),
            )
        };
        let text = |buffer: &[u16], len: i32| String::from_utf16_lossy(&buffer[..(len.max(1) - 1) as usize]);
        format!("{} {}", text(&date, date_len), text(&clock, clock_len))
    }
}

#[cfg(not(windows))]
mod native {
    use super::LocalTime;

    pub fn now() -> LocalTime {
        let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let days = seconds.as_secs() / 86_400;
        let (year, month, day) = civil_from_days(days as i64);
        let of_day = seconds.as_secs() % 86_400;
        LocalTime {
            year,
            month,
            day,
            hour: (of_day / 3600) as u16,
            minute: (of_day / 60 % 60) as u16,
            second: (of_day % 60) as u16,
            millisecond: seconds.subsec_millis() as u16,
            offset_minutes: 0,
        }
    }

    /// Howard Hinnant's `civil_from_days`.
    fn civil_from_days(days: i64) -> (u16, u16, u16) {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        (year as u16, month as u16, day as u16)
    }

    pub fn general_date_time(time: &LocalTime) -> String {
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", time.year, time.month, time.day, time.hour, time.minute, time.second)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(level: Level, message: &str) -> LogEvent {
        let time = LocalTime { year: 2026, month: 12, day: 2, hour: 16, minute: 50, second: 46, millisecond: 7, offset_minutes: 540 };
        LogEvent { time, level, message: message.to_string() }
    }

    #[test]
    fn the_window_shows_the_time_and_the_level_abbreviation() {
        assert_eq!(event(Level::Information, "Autosave skipped").display_text(), "[16:50:46 INF] Autosave skipped");
    }

    #[test]
    fn the_log_file_line_has_the_date_milliseconds_and_offset() {
        assert_eq!(event(Level::Warning, "x").file_line(), "2026-12-02 16:50:46.007 +09:00 [WRN] x\r\n");
    }

    #[test]
    fn the_filter_ignores_case_and_levels_below_the_lowest() {
        let error = event(Level::Error, "Failed to load Singer");

        assert!(error.matches(Level::Warning, "singer"));
        assert!(!error.matches(Level::Fatal, ""));
        assert!(!error.matches(Level::Verbose, "phonemizer"));
    }

    #[test]
    fn only_the_apps_crates_are_logged() {
        assert!(is_app_target("openutau_core::util"));
        assert!(is_app_target("OpenUtau::views::main_window"));
        assert!(!is_app_target("gpui::window"));
    }
}
