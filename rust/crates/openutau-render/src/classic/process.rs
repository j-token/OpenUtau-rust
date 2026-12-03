//! External tool runs (C# `Util/ProcessRunner.cs`, `Util/WineRunner.cs`).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// `ProcessRunner.DebugSwitch`: the tools' standard output is logged too while it is set,
/// which the developer window does while it is open.
pub static DEBUG_SWITCH: AtomicBool = AtomicBool::new(false);

/// .NET's `ManagedThreadId`, which the log lines carry: the number in the thread's id.
fn thread_number() -> String {
    let id = format!("{:?}", thread::current().id());
    id.chars().filter(char::is_ascii_digit).collect()
}

/// Runs `file` with a command line in .NET argument syntax and returns its stdout and stderr,
/// followed by `Exit code N` or `Killed due to timeout.`.
pub(crate) fn run(file: &Path, args: &str, work_dir: Option<&Path>, timeout: Duration) -> anyhow::Result<String> {
    if !file.is_file() {
        anyhow::bail!("Executable {} not found.", file.display());
    }
    let mut command = Command::new(file);
    set_args(&mut command, args);
    command.env("LANG", "ja_JP.utf8").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = work_dir {
        command.current_dir(dir);
    }
    hide_window(&mut command);
    let mut child = command.spawn()?;
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let out_reader = thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let err_reader = thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });

    let thread = thread_number();
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if started.elapsed() >= timeout {
            log::warn!("ProcessRunner >>> [thread-{thread}] Timeout, killing...");
            match child.kill() {
                Ok(()) => log::warn!("ProcessRunner >>> [thread-{thread}] Killed."),
                Err(e) => log::error!("ProcessRunner >>> [thread-{thread}] Failed to kill\n{e}"),
            }
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(5));
    };
    let mut output = out_reader.join().unwrap_or_default();
    let errors = err_reader.join().unwrap_or_default();
    if DEBUG_SWITCH.load(Ordering::Relaxed) {
        for line in output.lines() {
            log::info!("ProcessRunner >>> [thread-{thread}] {line}");
        }
    }
    for line in errors.lines() {
        log::error!("ProcessRunner >>> [thread-{thread}] {line}");
    }
    output.push_str(&errors);
    match status {
        Some(status) => output.push_str(&format!("Exit code {}", status.code().unwrap_or(-1))),
        None => output.push_str("Killed due to timeout.\n"),
    }
    Ok(output)
}

/// Runs a Windows tool through wine.
pub(crate) fn run_wine(wine_path: &str, file: &Path, args: &str, work_dir: Option<&Path>, timeout: Duration) -> anyhow::Result<String> {
    run(Path::new(wine_path), &format!("{} {args}", file.display()), work_dir, timeout)
}

#[cfg(windows)]
fn set_args(command: &mut Command, args: &str) {
    use std::os::windows::process::CommandExt;
    command.raw_arg(args);
}

#[cfg(not(windows))]
fn set_args(command: &mut Command, args: &str) {
    command.args(split_args(args));
}

#[cfg(windows)]
fn hide_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_window(_command: &mut Command) {}

/// Splits a command line the way .NET does on Unix: whitespace separates, double quotes group.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn split_args(args: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    for c in args.chars() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    result.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        result.push(current);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_args_keeps_quoted_spaces_and_empty_quotes() {
        assert_eq!(split_args(r#""a b.wav" out "" 100 !120"#), vec!["a b.wav", "out", "", "100", "!120"]);
    }
}
