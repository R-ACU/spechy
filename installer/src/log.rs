//! Log in %TEMP%\spechy-setup.log (appends; starts over above 1 MB).
use std::{fs::OpenOptions, io::Write, path::PathBuf, sync::Mutex};

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

pub fn path() -> PathBuf {
    std::env::temp_dir().join("spechy-setup.log")
}

pub fn init() {
    let path = path();
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
        if let Ok(mut slot) = LOG.lock() {
            *slot = Some(file);
        }
    }
}

fn stamp() -> String {
    #[cfg(windows)]
    unsafe {
        let t = windows::Win32::System::SystemInformation::GetLocalTime();
        return format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
        );
    }
    #[allow(unreachable_code)]
    String::new()
}

pub fn write(message: &str) {
    if let Ok(mut slot) = LOG.lock() {
        if let Some(file) = slot.as_mut() {
            let _ = writeln!(file, "{} [{}] {}", stamp(), std::process::id(), message);
        }
    }
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(&format!($($arg)*)) };
}

/// The last lines of the log, for the copied error details.
pub fn tail(lines: usize) -> String {
    let text = std::fs::read_to_string(path()).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\r\n")
}
