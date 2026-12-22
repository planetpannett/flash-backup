//! Small helpers used everywhere: errors, formatting, paths, JSON files.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::{DateTime, Local};

pub const APP_NAME: &str = "Flash Backup";
pub const SERVICE_NAME: &str = "FlashBackup";
pub const STARTUP_TASK: &str = "Flash Backup";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const NIL_GUID: &str = "00000000-0000-0000-0000-000000000000";
/// Folder inside zip backups that holds Flash Backup's own files (name kept from Vaultline).
pub const META_FOLDER: &str = "_vaultline/";
pub const MANIFEST_ENTRY: &str = "_vaultline/manifest.json";
pub const INDEX_ENTRY: &str = "_vaultline/index.json";
pub const PARTIAL_SUFFIX: &str = ".vlpartial";
pub const GITHUB_REPO: &str = "planetpannett/flash-backup";

// ------------------------------------------------------------------ errors

/// An error with a message that can be shown to the user as it is.
#[derive(Debug, Clone)]
pub struct Error {
    pub message: String,
    pub cancelled: bool,
}

impl Error {
    pub fn msg(message: impl Into<String>) -> Self {
        Error { message: message.into(), cancelled: false }
    }

    pub fn cancelled() -> Self {
        Error { message: "Cancelled.".into(), cancelled: true }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::msg(io_message(&e))
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::msg(format!("Bad data: {e}"))
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(e: zip::result::ZipError) -> Self {
        match e {
            zip::result::ZipError::Io(io) => Error::from(io),
            zip::result::ZipError::InvalidPassword => Error::msg("The password is wrong."),
            other => Error::msg(format!("The zip file is damaged or unreadable: {other}")),
        }
    }
}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error::msg(s)
    }
}

impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error::msg(s)
    }
}

pub type Res<T> = Result<T, Error>;

#[macro_export]
macro_rules! bail {
    ($($arg:tt)*) => { return Err($crate::util::Error::msg(format!($($arg)*))) };
}

/// A friendlier text for common Windows file errors.
pub fn io_message(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(2) | Some(3) => "not found".into(),
        Some(5) => "access denied".into(),
        Some(32) => "the file is in use by another program".into(),
        Some(33) => "part of the file is locked by another program".into(),
        Some(39) | Some(112) => "the disk is full".into(),
        Some(53) | Some(67) => "the network location can't be reached".into(),
        Some(1326) => "the user name or password is wrong".into(),
        Some(362) | Some(388) | Some(390) => "the file is in the cloud and not stored on this PC".into(),
        _ => e.to_string(),
    }
}

// ------------------------------------------------------------------ ids and names

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub fn machine_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

// ------------------------------------------------------------------ formatting

pub fn fmt_bytes(bytes: i64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v.abs() >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{} B", group(bytes))
    } else if v >= 100.0 {
        format!("{:.0} {}", v, UNITS[u])
    } else {
        format!("{:.1} {}", v, UNITS[u])
    }
}

/// 12345 → "12,345".
pub fn group(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

pub fn fmt_duration(secs: i64) -> String {
    if secs < 1 {
        "under 1s".into()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

pub fn fmt_when(dt: Option<DateTime<Local>>) -> String {
    let Some(d) = dt else { return "—".into() };
    let today = Local::now().date_naive();
    let day = d.date_naive();
    if day == today {
        format!("Today {}", d.format("%H:%M"))
    } else if Some(day) == today.pred_opt() {
        format!("Yesterday {}", d.format("%H:%M"))
    } else if Some(day) == today.succ_opt() {
        format!("Tomorrow {}", d.format("%H:%M"))
    } else {
        d.format("%a %-d %b %Y, %H:%M").to_string()
    }
}

pub fn fmt_rate(bytes_per_sec: f64) -> String {
    if bytes_per_sec <= 0.0 {
        String::new()
    } else {
        format!("{}/s", fmt_bytes(bytes_per_sec as i64))
    }
}

// ------------------------------------------------------------------ dates in JSON

/// Dates as written by .NET (with or without an offset, any number of fraction digits).
pub mod dt {
    use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn parse(s: &str) -> Option<DateTime<Local>> {
        if let Ok(d) = DateTime::parse_from_rfc3339(s) {
            return Some(d.with_timezone(&Local));
        }
        for f in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S"] {
            if let Ok(n) = NaiveDateTime::parse_from_str(s, f) {
                return Local.from_local_datetime(&n).earliest();
            }
        }
        None
    }

    pub fn serialize<S: Serializer>(d: &DateTime<Local>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&d.to_rfc3339())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<DateTime<Local>, D::Error> {
        let s = String::deserialize(d)?;
        Ok(parse(&s).unwrap_or_else(|| Local.timestamp_opt(0, 0).unwrap()))
    }

    pub mod option {
        use super::*;

        pub fn serialize<S: Serializer>(d: &Option<DateTime<Local>>, s: S) -> Result<S::Ok, S::Error> {
            match d {
                Some(d) => s.serialize_str(&d.to_rfc3339()),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DateTime<Local>>, D::Error> {
            let s: Option<String> = Option::deserialize(d)?;
            Ok(s.as_deref().and_then(parse))
        }
    }
}

// ------------------------------------------------------------------ folders

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("FlashBackup.exe"))
}

pub fn exe_dir() -> PathBuf {
    exe_path().parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
}

/// True when running from a portable copy (a portable.txt file sits next to the program).
pub fn is_portable() -> bool {
    exe_dir().join("portable.txt").exists()
}

fn program_data() -> PathBuf {
    std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
}

/// C:\ProgramData\Flash Backup (or FlashBackupData next to a portable copy). Moves an old
/// Vaultline folder across the first time.
pub fn data_dir() -> &'static Path {
    DATA_DIR.get_or_init(|| {
        let (dir, legacy) = if is_portable() {
            (exe_dir().join("FlashBackupData"), exe_dir().join("VaultlineData"))
        } else {
            (program_data().join(APP_NAME), program_data().join("Vaultline"))
        };
        if !dir.exists() && legacy.exists() {
            let _ = std::fs::rename(&legacy, &dir);
        }
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
}

pub fn log_dir() -> PathBuf {
    data_dir().join("logs")
}

// ------------------------------------------------------------------ JSON files

pub fn load_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    match serde_json::from_str(text) {
        Ok(v) => Some(v),
        Err(e) => {
            // Keep a copy of a damaged file rather than silently overwriting it.
            crate::log::warn(&format!("{} couldn't be read ({e}); a copy was kept.", path.display()));
            let bad = path.with_extension(format!("bad-{}", Local::now().format("%Y%m%d%H%M%S")));
            let _ = std::fs::copy(path, bad);
            None
        }
    }
}

fn write_swap(path: &Path, bytes: &[u8]) -> Res<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn save_json<T: serde::Serialize>(path: &Path, value: &T) -> Res<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_swap(path, &serde_json::to_vec_pretty(value)?)
}

fn backup_of(path: &Path) -> PathBuf {
    path.with_extension("backup.json")
}

/// A JSON file whose contents mustn't be lost (tasks, history, settings). It's only ever saved
/// over after it was read: a file that's there but can't be opened (locked by another program,
/// no access) is never taken for an empty one.
pub struct KeptFile {
    path: PathBuf,
    /// Also keep a second copy of the last good save.
    second_copy: bool,
    /// Why the file couldn't be read; nothing is saved while this is set.
    blocked: std::sync::Mutex<Option<String>>,
}

impl KeptFile {
    /// Opens the file and returns what's in it (the default when there's no file yet).
    pub fn open<T: serde::de::DeserializeOwned + Default>(path: PathBuf, second_copy: bool) -> (KeptFile, T) {
        let f = KeptFile { path, second_copy, blocked: std::sync::Mutex::new(None) };
        let v = match f.read() {
            Ok(v) => v,
            Err(e) => {
                crate::log::error(&e.message);
                *f.blocked.lock().unwrap() = Some(e.message);
                T::default()
            }
        };
        (f, v)
    }

    fn read<T: serde::de::DeserializeOwned + Default>(&self) -> Res<T> {
        let mut last = String::new();
        for attempt in 0..15 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            match std::fs::read(&self.path) {
                Ok(b) => {
                    let text = String::from_utf8_lossy(&b);
                    return match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
                        Ok(v) => Ok(v),
                        Err(e) => {
                            crate::log::warn(&format!("{} is damaged ({e}); a copy of it was kept.", self.path.display()));
                            let bad = self.path.with_extension(format!("bad-{}", Local::now().format("%Y%m%d%H%M%S")));
                            std::fs::copy(&self.path, bad)?;
                            Ok(self.read_second().unwrap_or_default())
                        }
                    };
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(self.read_second().unwrap_or_default()),
                Err(e) => {
                    let denied = e.kind() == std::io::ErrorKind::PermissionDenied;
                    last = io_message(&e);
                    if denied && attempt >= 3 {
                        break; // no access, rather than briefly locked
                    }
                }
            }
        }
        bail!("{} couldn't be opened ({last}). It was left as it is, and nothing will be saved over it.", self.path.display())
    }

    fn read_second<T: serde::de::DeserializeOwned>(&self) -> Option<T> {
        if !self.second_copy {
            return None;
        }
        let v = std::fs::read(backup_of(&self.path)).ok().and_then(|b| serde_json::from_slice(&b).ok())?;
        crate::log::warn(&format!("Using the second copy of {}.", self.path.display()));
        Some(v)
    }

    /// If the file couldn't be read before, tries again: Some(contents) when it can be now.
    /// An error means it still can't, so nothing may be saved.
    pub fn retry<T: serde::de::DeserializeOwned + Default>(&self) -> Res<Option<T>> {
        let mut blocked = self.blocked.lock().unwrap();
        if blocked.is_none() {
            return Ok(None);
        }
        let v = self.read()?;
        *blocked = None;
        Ok(Some(v))
    }

    pub fn save<T: serde::Serialize>(&self, value: &T) -> Res<()> {
        if let Some(why) = self.blocked.lock().unwrap().as_ref() {
            return Err(Error::msg(why.clone()));
        }
        save_json(&self.path, value)?;
        if self.second_copy {
            let _ = write_swap(&backup_of(&self.path), &serde_json::to_vec_pretty(value)?);
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ paths

pub fn safe_file_name(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 32 { '_' } else { c })
        .collect();
    let mut s = s.trim_matches(|c| c == ' ' || c == '.').to_string();
    if s.chars().count() > 120 {
        s = s.chars().take(120).collect::<String>().trim().to_string();
    }
    if s.is_empty() {
        "Backup".into()
    } else {
        s
    }
}

pub fn unique(name: &str, used: &mut HashSet<String>) -> String {
    let mut candidate = name.to_string();
    let mut i = 2;
    while !used.insert(candidate.to_lowercase()) {
        candidate = format!("{name} ({i})");
        i += 1;
    }
    candidate
}

pub fn with_slash(p: &str) -> String {
    if p.ends_with('\\') {
        p.to_string()
    } else {
        format!("{p}\\")
    }
}

/// Makes a path absolute and tidies it (no trailing backslash except on "C:\").
pub fn full_path(p: &str) -> String {
    let p = p.trim().replace('/', "\\");
    if p.len() == 2 && p.as_bytes()[1] == b':' {
        return format!("{p}\\");
    }
    let abs = if Path::new(&p).is_absolute() || p.starts_with("\\\\") {
        p
    } else {
        std::env::current_dir().map(|d| d.join(&p).to_string_lossy().to_string()).unwrap_or(p)
    };
    let trimmed = abs.trim_end_matches('\\');
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        format!("{trimmed}\\")
    } else {
        trimmed.to_string()
    }
}

/// "C:\Users\x" → "C:\", "\\server\share\x" → "\\server\share\".
pub fn path_root(p: &str) -> String {
    let p = p.replace('/', "\\");
    if let Some(rest) = p.strip_prefix("\\\\") {
        let parts: Vec<&str> = rest.split('\\').collect();
        if parts.len() >= 2 {
            return format!("\\\\{}\\{}\\", parts[0], parts[1]);
        }
        return p;
    }
    if p.len() >= 2 && p.as_bytes()[1] == b':' {
        return format!("{}\\", &p[..2]);
    }
    String::new()
}

pub fn is_unc(p: &str) -> bool {
    p.starts_with("\\\\") && !p.starts_with("\\\\?\\") && !p.starts_with("\\\\.\\")
}

/// Path of `child` relative to `parent`, "" if equal, or None if outside.
pub fn relative_if_inside(parent: &str, child: &str) -> Option<String> {
    let p = with_slash(&full_path(parent)).to_lowercase();
    let c_full = with_slash(&full_path(child));
    let c = c_full.to_lowercase();
    if c == p {
        return Some(String::new());
    }
    if c.starts_with(&p) {
        Some(c_full[p.len()..].trim_end_matches('\\').to_string())
    } else {
        None
    }
}

pub fn file_name(p: &str) -> String {
    let t = p.trim_end_matches('\\');
    t.rsplit('\\').next().unwrap_or(t).to_string()
}

pub fn ext_lower(p: &str) -> String {
    let n = file_name(p);
    match n.rfind('.') {
        Some(i) if i > 0 => n[i..].to_lowercase(),
        _ => String::new(),
    }
}

pub fn try_delete(p: &Path) {
    if p.exists() {
        if let Ok(meta) = std::fs::metadata(p) {
            let mut perms = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(p, perms);
        }
        let _ = std::fs::remove_file(p);
    }
}

pub fn dir_size(dir: &Path) -> i64 {
    let mut total = 0i64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if let Ok(m) = e.metadata() {
                total += m.len() as i64;
            }
        }
    }
    total
}

// ------------------------------------------------------------------ wildcards

/// Case-insensitive match with * and ? (like Windows' simple expressions).
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Name and path patterns to skip. Patterns without a backslash match any file/folder name.
#[derive(Clone, Default)]
pub struct Exclusions {
    names: Vec<String>,
    paths: Vec<String>,
    folders: Vec<String>,
}

const BUILT_IN_EXCLUDES: [&str; 12] = [
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "DumpStack.log",
    "DumpStack.log.tmp",
    "System Volume Information",
    "$Recycle.Bin",
    "$WinREAgent",
    "*.vlpartial",
    "*.vlrestore",
    "*.vlsync",
    "*.vlpart*",
];

impl Exclusions {
    pub fn new<'a>(user: impl IntoIterator<Item = &'a String>, skip_office_lock_files: bool) -> Self {
        let mut e = Exclusions::default();
        let mut all: Vec<String> = BUILT_IN_EXCLUDES.iter().map(|s| s.to_string()).collect();
        all.extend(user.into_iter().cloned());
        if skip_office_lock_files {
            all.push("~$*".into());
        }
        for raw in all {
            let p = raw.trim().replace('/', "\\").trim_matches('\\').to_string();
            if p.is_empty() {
                continue;
            }
            if p.contains('\\') {
                e.paths.push(p);
            } else {
                e.names.push(p);
            }
        }
        e
    }

    pub fn add(&mut self, pattern: &str) {
        let p = pattern.trim().replace('/', "\\").trim_matches('\\').to_string();
        if p.contains('\\') {
            self.paths.push(p);
        } else if !p.is_empty() {
            self.names.push(p);
        }
    }

    /// Excludes a folder given relative to the source (used for a destination inside the source).
    pub fn add_relative_folder(&mut self, rel: &str) {
        self.folders.push(rel.trim_matches('\\').to_lowercase());
    }

    pub fn is_excluded(&self, name: &str, rel: &str) -> bool {
        self.names.iter().any(|p| wildcard(p, name))
            || self.paths.iter().any(|p| wildcard(p, rel))
            || self.folders.iter().any(|f| rel.eq_ignore_ascii_case(f))
    }

    /// True if the path or any folder above it is excluded.
    pub fn is_excluded_path(&self, rel: &str) -> bool {
        let mut current = String::new();
        for part in rel.split('\\').filter(|s| !s.is_empty()) {
            if !current.is_empty() {
                current.push('\\');
            }
            current.push_str(part);
            if self.is_excluded(part, &current) {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(wildcard("*.tmp", "a.TMP"));
        assert!(wildcard("~$*", "~$doc.docx"));
        assert!(!wildcard("*.tmp", "a.tmpx"));
        assert!(wildcard("a?c", "abc"));
        assert!(wildcard("*", ""));
    }

    #[test]
    fn bytes() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(1536), "1.5 KB");
        assert_eq!(group(1234567), "1,234,567");
    }

    #[test]
    fn roots() {
        assert_eq!(path_root(r"C:\Users\a"), r"C:\");
        assert_eq!(path_root(r"\\nas\share\x\y"), r"\\nas\share\");
        assert_eq!(relative_if_inside(r"C:\a", r"C:\a\b\c").as_deref(), Some(r"b\c"));
        assert_eq!(relative_if_inside(r"C:\a", r"C:\ab"), None);
    }

    #[test]
    fn dates() {
        assert!(dt::parse("2026-11-29T02:00:00.1234567+00:00").is_some());
        assert!(dt::parse("2026-11-29T02:00:00").is_some());
    }
}
