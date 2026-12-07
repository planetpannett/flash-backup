//! Daily log files in C:\ProgramData\Flash Backup\logs (kept for 30 days).

use std::io::Write;
use std::sync::Mutex;

use chrono::Local;

static GATE: Mutex<()> = Mutex::new(());

pub fn init() {
    let dir = crate::util::log_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 86400);
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("FlashBackup-") && name.ends_with(".log") {
                if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                    if m < cutoff {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        }
    }
}

fn write(level: &str, message: &str) {
    let now = Local::now();
    let line = format!("{} {} {}\r\n", now.format("%Y-%m-%d %H:%M:%S"), level, message);
    let _g = GATE.lock().unwrap_or_else(|e| e.into_inner());
    let path = crate::util::log_dir().join(format!("FlashBackup-{}.log", now.format("%Y-%m-%d")));
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
    #[cfg(debug_assertions)]
    eprint!("{line}");
}

pub fn info(message: &str) {
    write("INFO ", message);
}

pub fn warn(message: &str) {
    write("WARN ", message);
}

pub fn error(message: &str) {
    write("ERROR", message);
}

/// Today's log file (for "View log").
pub fn today_file() -> std::path::PathBuf {
    crate::util::log_dir().join(format!("FlashBackup-{}.log", Local::now().format("%Y-%m-%d")))
}

/// The log file of a given day (falls back to the log folder when that day has none).
pub fn file_for(day: chrono::NaiveDate) -> std::path::PathBuf {
    let f = crate::util::log_dir().join(format!("FlashBackup-{}.log", day.format("%Y-%m-%d")));
    if f.exists() {
        f
    } else {
        crate::util::log_dir()
    }
}
