// Optional `--debug` logger: appends to %LOCALAPPDATA%\YandexMusicRs\debug.log.
// Never log cookie values, tokens or any other credential material.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static LOGGER: OnceLock<Mutex<Option<File>>> = OnceLock::new();

pub fn log_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| {
        let mut p = PathBuf::from(base);
        p.push("YandexMusicRs");
        p.push("debug.log");
        p
    })
}

/// Enables debug logging. Returns the log path when the file could be opened.
pub fn init() -> Option<PathBuf> {
    let path = log_path()?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    let _ = LOGGER.set(Mutex::new(Some(file)));
    Some(path)
}

pub fn write_args(args: std::fmt::Arguments) {
    let Some(cell) = LOGGER.get() else {
        return;
    };
    let Ok(mut guard) = cell.lock() else {
        return;
    };
    let Some(file) = guard.as_mut() else {
        return;
    };
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let _ = writeln!(file, "[{ms}] {args}");
    let _ = file.flush();
}

macro_rules! dlog {
    ($($arg:tt)*) => {
        $crate::debug::write_args(format_args!($($arg)*))
    };
}
